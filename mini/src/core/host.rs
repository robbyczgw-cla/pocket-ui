//! The libretro side of the built-in player: a core (`*_libretro.so`) opened with `dlopen`, its entry points found with
//! `dlsym`, and the callbacks it calls back into. Software cores only: a core that asks for OpenGL
//! (`SET_HW_RENDER`) is refused and marked, and the player hands the game to the system's own launcher instead.
//!
//! libretro's callbacks carry no pointer of ours, so what they fill (the frame, the sound, the buttons, the options)
//! lives in one thread-local [`Shared`]. The core runs on the thread that calls [`Core::run`]; a call from any other
//! thread finds nothing there and is answered with nothing (no crash, no shared state between threads).
//!
//! Per frame nothing is allocated: the frame is converted into a buffer that only grows when the core's size grows,
//! the sound goes into a buffer that is emptied, never freed, after each frame.

use std::cell::RefCell;
use std::ffi::{c_char, c_uint, c_void, CStr, CString};
use std::path::{Path, PathBuf};

use super::video::RawFrame;
use crate::core_registry::CoreOptionsMap;

pub const PIXEL_0RGB1555: u32 = 0;
pub const PIXEL_XRGB8888: u32 = 1;
pub const PIXEL_RGB565: u32 = 2;

/// libretro.h's environment commands this host answers.
pub mod env {
    pub const SET_ROTATION: u32 = 1;
    pub const GET_CAN_DUPE: u32 = 3;
    pub const SET_MESSAGE: u32 = 6;
    pub const SET_PERFORMANCE_LEVEL: u32 = 8;
    pub const GET_SYSTEM_DIRECTORY: u32 = 9;
    pub const SET_PIXEL_FORMAT: u32 = 10;
    pub const SET_INPUT_DESCRIPTORS: u32 = 11;
    pub const SET_HW_RENDER: u32 = 14;
    pub const GET_VARIABLE: u32 = 15;
    pub const SET_VARIABLES: u32 = 16;
    pub const GET_VARIABLE_UPDATE: u32 = 17;
    pub const SET_SUPPORT_NO_GAME: u32 = 18;
    pub const GET_INPUT_DEVICE_CAPABILITIES: u32 = 24;
    pub const GET_LOG_INTERFACE: u32 = 27;
    pub const GET_CORE_ASSETS_DIRECTORY: u32 = 30;
    pub const GET_SAVE_DIRECTORY: u32 = 31;
    pub const SET_SYSTEM_AV_INFO: u32 = 32;
    pub const SET_CONTROLLER_INFO: u32 = 35;
    pub const SET_GEOMETRY: u32 = 37;
    pub const EXPERIMENTAL: u32 = 0x10000;
    pub const GET_AUDIO_VIDEO_ENABLE: u32 = 47 | EXPERIMENTAL;
    pub const GET_INPUT_BITMASKS: u32 = 51 | EXPERIMENTAL;
    pub const GET_CORE_OPTIONS_VERSION: u32 = 52;
}

pub const DEVICE_JOYPAD: c_uint = 1;
/// `RETRO_DEVICE_ID_JOYPAD_MASK`: all buttons as one bit field (with `GET_INPUT_BITMASKS`).
pub const JOYPAD_MASK: c_uint = 256;
pub const MEMORY_SAVE_RAM: c_uint = 0;
pub const MEMORY_RTC: c_uint = 1;

/// RetroPad button ids (libretro.h `RETRO_DEVICE_ID_JOYPAD_*`).
pub mod pad {
    pub const B: u32 = 0;
    pub const Y: u32 = 1;
    pub const SELECT: u32 = 2;
    pub const START: u32 = 3;
    pub const UP: u32 = 4;
    pub const DOWN: u32 = 5;
    pub const LEFT: u32 = 6;
    pub const RIGHT: u32 = 7;
    pub const A: u32 = 8;
    pub const X: u32 = 9;
    pub const L: u32 = 10;
    pub const R: u32 = 11;
    pub const L2: u32 = 12;
    pub const R2: u32 = 13;
}

#[repr(C)]
struct SystemInfo {
    library_name: *const c_char,
    library_version: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Geometry {
    pub base_width: c_uint,
    pub base_height: c_uint,
    pub max_width: c_uint,
    pub max_height: c_uint,
    pub aspect_ratio: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Timing {
    pub fps: f64,
    pub sample_rate: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AvInfo {
    pub geometry: Geometry,
    pub timing: Timing,
}

#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}

#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}

type EnvFn = unsafe extern "C" fn(c_uint, *mut c_void) -> bool;
type VideoFn = unsafe extern "C" fn(*const c_void, c_uint, c_uint, usize);
type SampleFn = unsafe extern "C" fn(i16, i16);
type BatchFn = unsafe extern "C" fn(*const i16, usize) -> usize;
type PollFn = unsafe extern "C" fn();
type StateFn = unsafe extern "C" fn(c_uint, c_uint, c_uint, c_uint) -> i16;

/// The core's entry points.
struct Api {
    init: unsafe extern "C" fn(),
    deinit: unsafe extern "C" fn(),
    api_version: unsafe extern "C" fn() -> c_uint,
    get_system_info: unsafe extern "C" fn(*mut SystemInfo),
    get_system_av_info: unsafe extern "C" fn(*mut AvInfo),
    set_environment: unsafe extern "C" fn(EnvFn),
    set_video_refresh: unsafe extern "C" fn(VideoFn),
    set_audio_sample: unsafe extern "C" fn(SampleFn),
    set_audio_sample_batch: unsafe extern "C" fn(BatchFn),
    set_input_poll: unsafe extern "C" fn(PollFn),
    set_input_state: unsafe extern "C" fn(StateFn),
    set_controller_port_device: unsafe extern "C" fn(c_uint, c_uint),
    reset: unsafe extern "C" fn(),
    run: unsafe extern "C" fn(),
    serialize_size: unsafe extern "C" fn() -> usize,
    serialize: unsafe extern "C" fn(*mut c_void, usize) -> bool,
    unserialize: unsafe extern "C" fn(*const c_void, usize) -> bool,
    load_game: unsafe extern "C" fn(*const GameInfo) -> bool,
    unload_game: unsafe extern "C" fn(),
    get_memory_data: unsafe extern "C" fn(c_uint) -> *mut c_void,
    get_memory_size: unsafe extern "C" fn(c_uint) -> usize,
}

/// What the callbacks fill and read. One per thread (`SHARED`).
#[derive(Default)]
pub struct Shared {
    pub format: u32,
    pub rotation: u32,
    /// The core asked for OpenGL: the game goes to the system's launcher.
    pub hw_render_asked: bool,
    pub av: AvInfo,
    /// The geometry or the timing changed during a frame (`SET_GEOMETRY`, `SET_SYSTEM_AV_INFO`).
    pub av_changed: bool,
    pub system_dir: CString,
    pub save_dir: CString,
    /// Core options (Cortex-A7 60 FPS defaults + RetroArch `.opt` overrides + core declarations).
    pub options: CoreOptionsMap,
    /// The last raw frame from the core, packed tightly for zero-alloc blitting via `core_video::BlitPlan`.
    pub raw: RawFrame,
    /// A new frame came in the last `run` (not a dupe).
    pub fresh: bool,
    /// Skip storing frames (fast forward's frames that are not shown).
    pub skip_video: bool,
    /// Stereo samples of the last `run`, interleaved.
    pub audio: Vec<i16>,
    /// The RetroPad buttons held (bit = RetroPad id).
    pub pad: u16,
}

thread_local! {
    static SHARED: RefCell<Shared> = RefCell::new(Shared::default());
}

/// Runs `f` with this thread's shared state.
pub fn with<R>(f: impl FnOnce(&mut Shared) -> R) -> R {
    SHARED.with(|s| f(&mut s.borrow_mut()))
}

/// The most sound a frame may leave (two seconds of 48 kHz stereo): a core that never stops is cut there.
const MAX_AUDIO: usize = 2 * 48_000 * 2;

/// libretro's `RETRO_HW_FRAME_BUFFER_VALID`: a frame drawn with OpenGL, `(void *)-1`, never pixels to read.
pub const HW_FRAME_BUFFER_VALID: usize = usize::MAX;
/// The widest and tallest software frame taken.
pub const MAX_FRAME_SIDE: u32 = 2048;
/// The most bytes one frame's rows may span.
pub const MAX_FRAME_BYTES: usize = 4 << 20;
/// The most stereo frames one `audio_sample_batch` call is read for.
pub const MAX_BATCH_FRAMES: usize = 65_536;
/// The largest core memory (battery save, clock) looked at.
pub const MAX_CORE_MEMORY: usize = 4 << 20;
/// The largest state the player keeps in memory (slots, resume point, the snapshot before a load).
pub const MAX_STATE_BYTES: usize = 8 << 20;

/// How many bytes a frame of `width` x `height` pixels of `bpp` bytes, `pitch` bytes a row, spans from `data`: None
/// for no pixels to read (null, a duplicate, an OpenGL frame), sizes out of range, a pitch shorter than a row, or any
/// sum that would not fit (a 32-bit handheld's `usize`). Checked before any slice is made of the core's pointer.
pub fn frame_span(data: usize, width: u32, height: u32, pitch: usize, bpp: usize) -> Option<usize> {
    if data == 0 || data == HW_FRAME_BUFFER_VALID {
        return None;
    }
    if !(1..=MAX_FRAME_SIDE).contains(&width) || !(1..=MAX_FRAME_SIDE).contains(&height) {
        return None;
    }
    let row_bytes = (width as usize).checked_mul(bpp)?;
    if pitch < row_bytes {
        return None;
    }
    let span = pitch.checked_mul(height as usize - 1)?.checked_add(row_bytes)?;
    if span > MAX_FRAME_BYTES || span > isize::MAX as usize {
        return None;
    }
    data.checked_add(span)?;
    Some(span)
}

/// How many stereo frames of an `audio_sample_batch` call are read: none for a null pointer, at most
/// [`MAX_BATCH_FRAMES`].
pub fn batch_frames(data: usize, frames: usize) -> usize {
    if data == 0 {
        return 0;
    }
    let n = frames.min(MAX_BATCH_FRAMES);
    match n.checked_mul(4).and_then(|b| data.checked_add(b)) {
        Some(_) => n,
        None => 0,
    }
}

/// A core memory of `n` bytes at `data` as a length to slice: None for null, empty or more than [`MAX_CORE_MEMORY`].
pub fn core_memory_len(data: usize, n: usize) -> Option<usize> {
    (data != 0 && n > 0 && n <= MAX_CORE_MEMORY && n <= isize::MAX as usize && data.checked_add(n).is_some()).then_some(n)
}

/// A core's timing as the player uses it: frames a second in 15 to 120 (else 60), samples a second in 8000 to
/// 192000 (else 44100); NaN and infinities are never kept.
pub fn sane_timing(t: Timing) -> Timing {
    let fps = if t.fps.is_finite() && (15.0..=120.0).contains(&t.fps) { t.fps } else { 60.0 };
    let sample_rate = if t.sample_rate.is_finite() && (8000.0..=192_000.0).contains(&t.sample_rate) { t.sample_rate } else { 44_100.0 };
    Timing { fps, sample_rate }
}

/// A core's geometry as the player uses it: an aspect that is not a finite positive number is "none" (0, the
/// frame's own shape).
pub fn sane_geometry(mut g: Geometry) -> Geometry {
    if !(g.aspect_ratio.is_finite() && g.aspect_ratio > 0.0 && g.aspect_ratio < 100.0) {
        g.aspect_ratio = 0.0;
    }
    g
}

/// How long one frame at `fps` lasts (a NaN, zero or absurd rate counts as 60).
pub fn frame_period(fps: f64) -> std::time::Duration {
    std::time::Duration::from_secs_f64(1.0 / sane_timing(Timing { fps, sample_rate: 44_100.0 }).fps)
}

/// The core asked for OpenGL (`SET_HW_RENDER`) at any time since the game was loaded.
pub fn hw_render_requested() -> bool {
    with(|s| s.hw_render_asked)
}

pub(super) unsafe extern "C" fn cb_environment(cmd: c_uint, data: *mut c_void) -> bool {
    SHARED.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else { return false };
        environment(&mut s, cmd, data)
    })
}

/// A string option value read through `GET_VARIABLE`: kept alive in `Var::value`.
fn environment(s: &mut Shared, cmd: c_uint, data: *mut c_void) -> bool {
    // SAFETY (whole function): `data` is what libretro.h says each command carries; null is checked where a core might
    // pass it.
    unsafe {
        match cmd {
            env::SET_ROTATION => {
                if data.is_null() {
                    return false;
                }
                s.rotation = *(data as *const c_uint) % 4;
                true
            }
            env::GET_CAN_DUPE => {
                if !data.is_null() {
                    *(data as *mut bool) = true;
                }
                true
            }
            env::SET_MESSAGE => {
                if !data.is_null() {
                    let msg = *(data as *const *const c_char);
                    if !msg.is_null() {
                        crate::log(&format!("core message: {}", CStr::from_ptr(msg).to_string_lossy()));
                    }
                }
                true
            }
            env::SET_PERFORMANCE_LEVEL | env::SET_INPUT_DESCRIPTORS | env::SET_SUPPORT_NO_GAME | env::SET_CONTROLLER_INFO => true,
            env::GET_SYSTEM_DIRECTORY | env::GET_CORE_ASSETS_DIRECTORY | env::GET_SAVE_DIRECTORY => {
                if data.is_null() {
                    return false;
                }
                let dir = if cmd == env::GET_SAVE_DIRECTORY { &s.save_dir } else { &s.system_dir };
                *(data as *mut *const c_char) = dir.as_ptr();
                true
            }
            env::SET_PIXEL_FORMAT => {
                if data.is_null() {
                    return false;
                }
                let f = *(data as *const c_uint);
                if matches!(f, PIXEL_0RGB1555 | PIXEL_XRGB8888 | PIXEL_RGB565) {
                    s.format = f;
                    true
                } else {
                    false
                }
            }
            env::SET_HW_RENDER => {
                s.hw_render_asked = true;
                crate::log("core: asks for OpenGL (SET_HW_RENDER): refused, the system's launcher plays this game");
                false
            }
            env::GET_VARIABLE => {
                if data.is_null() {
                    return false;
                }
                let v = &mut *(data as *mut Variable);
                if v.key.is_null() {
                    return false;
                }
                let key = CStr::from_ptr(v.key).to_string_lossy();
                match s.options.get_cstr(&key) {
                    Some(x) => {
                        v.value = x.as_ptr();
                        true
                    }
                    None => {
                        v.value = std::ptr::null();
                        false
                    }
                }
            }
            env::SET_VARIABLES => {
                if data.is_null() {
                    return false;
                }
                let mut owned: Vec<(String, String)> = Vec::new();
                let mut p = data as *const Variable;
                while !(*p).key.is_null() {
                    let key = CStr::from_ptr((*p).key).to_string_lossy().into_owned();
                    let desc = if (*p).value.is_null() {
                        String::new()
                    } else {
                        CStr::from_ptr((*p).value).to_string_lossy().into_owned()
                    };
                    owned.push((key, desc));
                    p = p.add(1);
                }
                let pairs: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                s.options.load_set_variables(&pairs);
                true
            }
            env::GET_VARIABLE_UPDATE => {
                if !data.is_null() {
                    *(data as *mut bool) = s.options.take_updated();
                }
                true
            }
            env::GET_INPUT_DEVICE_CAPABILITIES => {
                if !data.is_null() {
                    *(data as *mut u64) = 1 << DEVICE_JOYPAD;
                }
                true
            }
            // libretro's logger is variadic, which a Rust callback cannot be: refused, as libretro.h allows; every
            // core then logs on its own (libretro-common falls back to stderr).
            env::GET_LOG_INTERFACE => false,
            env::SET_SYSTEM_AV_INFO => {
                if data.is_null() {
                    return false;
                }
                let av = *(data as *const AvInfo);
                s.av = AvInfo { geometry: sane_geometry(av.geometry), timing: sane_timing(av.timing) };
                s.av_changed = true;
                true
            }
            env::SET_GEOMETRY => {
                if data.is_null() {
                    return false;
                }
                s.av.geometry = sane_geometry(*(data as *const Geometry));
                s.av_changed = true;
                true
            }
            env::GET_AUDIO_VIDEO_ENABLE => {
                if !data.is_null() {
                    // Bit 0 video, bit 1 audio: a frame fast forward does not show needs no picture.
                    *(data as *mut i32) = if s.skip_video { 2 } else { 3 };
                }
                true
            }
            env::GET_INPUT_BITMASKS => true,
            // Version 0: the core offers its options with SET_VARIABLES (libretro-common does that by itself).
            env::GET_CORE_OPTIONS_VERSION => false,
            _ => false,
        }
    }
}

pub(super) unsafe extern "C" fn cb_video(data: *const c_void, width: c_uint, height: c_uint, pitch: usize) {
    SHARED.with(|s| {
        let Ok(mut s) = s.try_borrow_mut() else { return };
        if s.skip_video {
            return;
        }
        let (format, rotation) = (s.format, s.rotation);
        let bpp = if format == PIXEL_XRGB8888 { 4 } else { 2 };
        let Some(span) = frame_span(data as usize, width, height, pitch, bpp) else { return };
        // SAFETY: the core hands `height` rows of `pitch` bytes (the last row only needs its pixels); `frame_span`
        // checked every size and sum first.
        let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, span) };
        s.raw.store(bytes, width, height, pitch, format, rotation);
        s.fresh = true;
    })
}

unsafe extern "C" fn cb_sample(l: i16, r: i16) {
    SHARED.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            if s.audio.len() + 2 <= MAX_AUDIO {
                s.audio.push(l);
                s.audio.push(r);
            }
        }
    })
}

pub(super) unsafe extern "C" fn cb_batch(data: *const i16, frames: usize) -> usize {
    let frames = batch_frames(data as usize, frames);
    if frames == 0 {
        return 0;
    }
    SHARED.with(|s| {
        if let Ok(mut s) = s.try_borrow_mut() {
            let n = (frames * 2).min(MAX_AUDIO.saturating_sub(s.audio.len()));
            if data as usize % std::mem::align_of::<i16>() == 0 {
                // SAFETY: the core hands `frames` stereo frames (`batch_frames` bounded them), aligned.
                let pcm = unsafe { std::slice::from_raw_parts(data, n) };
                s.audio.extend_from_slice(pcm);
            } else {
                // SAFETY: as above, read one sample at a time from an unaligned buffer.
                s.audio.extend((0..n).map(|i| unsafe { std::ptr::read_unaligned(data.add(i)) }));
            }
        }
    });
    frames
}

unsafe extern "C" fn cb_poll() {}

unsafe extern "C" fn cb_state(port: c_uint, device: c_uint, _index: c_uint, id: c_uint) -> i16 {
    if port != 0 || device != DEVICE_JOYPAD {
        return 0;
    }
    SHARED.with(|s| {
        let pad = s.try_borrow().map_or(0, |s| s.pad);
        if id == JOYPAD_MASK {
            pad as i16
        } else if id < 16 {
            ((pad >> id) & 1) as i16
        } else {
            0
        }
    })
}

/// Why a core could not play a game here: the system's launcher plays it instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The core's file is not on the card.
    Missing(PathBuf),
    /// A mandatory BIOS file is missing from `<sd>/BIOS`.
    MissingBios(Vec<String>),
    /// `dlopen`, a missing entry point, or another libretro version.
    NotLoadable(String),
    /// The core wants OpenGL.
    HwRender,
    /// The game could not be read (too big, a zip with no game, damaged).
    Game(String),
    /// The core said no to the game.
    LoadFailed,
    /// The last start of this game on this core fell over while loading (it crashed): the system's launcher, once.
    FellOver,
    /// Another player holds the saves (`player.lock`): back to the shelf, nothing touched.
    Busy,
    Cancelled,
    SystemLauncher,
    UnsafeSave(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Missing(p) => write!(f, "no core at {}", p.display()),
            Refusal::MissingBios(files) => write!(f, "missing required BIOS in BIOS/: {}", files.join(", ")),
            Refusal::NotLoadable(e) => write!(f, "core not loadable: {e}"),
            Refusal::HwRender => write!(f, "the core needs OpenGL"),
            Refusal::Game(e) => write!(f, "game not readable: {e}"),
            Refusal::LoadFailed => write!(f, "the core did not load the game"),
            Refusal::FellOver => write!(f, "the core fell over loading this game last time"),
            Refusal::UnsafeSave(e) => write!(f, "Save unavailable: {e}"),
            Refusal::Cancelled => write!(f, "start cancelled"),
            Refusal::SystemLauncher => write!(f, "use the shared save"),
            Refusal::Busy => write!(f, "another player is running"),
        }
    }
}

/// What the core says about itself.
#[derive(Clone, Debug, Default)]
pub struct Info {
    pub name: String,
    pub version: String,
    pub extensions: Vec<String>,
    pub need_fullpath: bool,
    pub block_extract: bool,
}

/// A loaded core with a game in it.
pub struct Core {
    lib: *mut c_void,
    api: Api,
    pub info: Info,
    /// The ROM unpacked from a zip onto the card for a core that reads files itself: removed at the end.
    pub temp_rom: Option<UnpackedRom>,
    loaded: bool,
}

/// Where a game's files go, and the options chosen for its core.
pub struct Dirs {
    pub system: PathBuf,
    pub save: PathBuf,
    /// Where an unpacked ROM may go for a core that reads files itself (on the card, not in RAM).
    pub unpack: PathBuf,
    pub options: CoreOptionsMap,
}

/// The biggest game read into memory (a zip and what it unpacks to count together): the Mini has 128 MB.
pub const MAX_GAME_IN_RAM: u64 = 48 << 20;
/// The biggest game unpacked out of a zip (the largest Game Boy Advance cartridge): declared and actually unpacked.
pub const MAX_ZIP_ENTRY: u64 = 32 << 20;

fn sym<T: Copy>(lib: *mut c_void, name: &str) -> Result<T, String> {
    let c = CString::new(name).map_err(|e| e.to_string())?;
    // SAFETY: dlsym on a handle we opened; the symbol's type is libretro.h's.
    let p = unsafe { libc::dlsym(lib, c.as_ptr()) };
    if p.is_null() {
        return Err(format!("no {name}"));
    }
    // SAFETY: T is a function pointer type of the same size as a pointer.
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
}

fn dl_error() -> String {
    // SAFETY: dlerror returns a static C string or null.
    let e = unsafe { libc::dlerror() };
    if e.is_null() {
        "unknown".into()
    } else {
        // SAFETY: as above.
        unsafe { CStr::from_ptr(e) }.to_string_lossy().into_owned()
    }
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        // SAFETY: a C string from the core.
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

impl Core {
    /// Opens the core at `path` and asks it about itself (nothing loaded yet; `init` not called).
    pub fn open(path: &Path) -> Result<Core, Refusal> {
        if !path.is_file() {
            return Err(Refusal::Missing(path.to_path_buf()));
        }
        let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(|e| Refusal::NotLoadable(e.to_string()))?;
        // SAFETY: dlopen of a file path; the core's constructors run here.
        let lib = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            return Err(Refusal::NotLoadable(dl_error()));
        }
        let api = (|| -> Result<Api, String> {
            Ok(Api {
                init: sym(lib, "retro_init")?,
                deinit: sym(lib, "retro_deinit")?,
                api_version: sym(lib, "retro_api_version")?,
                get_system_info: sym(lib, "retro_get_system_info")?,
                get_system_av_info: sym(lib, "retro_get_system_av_info")?,
                set_environment: sym(lib, "retro_set_environment")?,
                set_video_refresh: sym(lib, "retro_set_video_refresh")?,
                set_audio_sample: sym(lib, "retro_set_audio_sample")?,
                set_audio_sample_batch: sym(lib, "retro_set_audio_sample_batch")?,
                set_input_poll: sym(lib, "retro_set_input_poll")?,
                set_input_state: sym(lib, "retro_set_input_state")?,
                set_controller_port_device: sym(lib, "retro_set_controller_port_device")?,
                reset: sym(lib, "retro_reset")?,
                run: sym(lib, "retro_run")?,
                serialize_size: sym(lib, "retro_serialize_size")?,
                serialize: sym(lib, "retro_serialize")?,
                unserialize: sym(lib, "retro_unserialize")?,
                load_game: sym(lib, "retro_load_game")?,
                unload_game: sym(lib, "retro_unload_game")?,
                get_memory_data: sym(lib, "retro_get_memory_data")?,
                get_memory_size: sym(lib, "retro_get_memory_size")?,
            })
        })();
        let api = match api {
            Ok(a) => a,
            Err(e) => {
                // SAFETY: our own handle, nothing of it in use.
                unsafe { libc::dlclose(lib) };
                return Err(Refusal::NotLoadable(e));
            }
        };
        // SAFETY: plain calls into the core as libretro.h orders them (version and info may come before init).
        let version = unsafe { (api.api_version)() };
        if version != 1 {
            // SAFETY: as above.
            unsafe { libc::dlclose(lib) };
            return Err(Refusal::NotLoadable(format!("libretro API {version}, not 1")));
        }
        let mut si = SystemInfo { library_name: std::ptr::null(), library_version: std::ptr::null(), valid_extensions: std::ptr::null(), need_fullpath: false, block_extract: false };
        // SAFETY: the core fills the struct with static strings.
        unsafe { (api.get_system_info)(&mut si) };
        let info = Info {
            name: cstr(si.library_name),
            version: cstr(si.library_version),
            extensions: cstr(si.valid_extensions).split('|').map(|e| e.trim().to_ascii_lowercase()).filter(|e| !e.is_empty()).collect(),
            need_fullpath: si.need_fullpath,
            block_extract: si.block_extract,
        };
        Ok(Core { lib, api, info, temp_rom: None, loaded: false })
    }

    /// `init` and the game: the callbacks set, the ROM read (from a zip when the core cannot), `load_game`, the
    /// controller plugged in. An OpenGL request at any point refuses the game (the core is unloaded again).
    pub fn load(&mut self, rom: &Path, dirs: Dirs) -> Result<AvInfo, Refusal> {
        if !crate::memory::room(20 << 20) { return Err(Refusal::Game("Low memory".into())); }
        let unpack = dirs.unpack;
        with(|s| {
            *s = Shared::default();
            s.system_dir = CString::new(dirs.system.as_os_str().as_encoded_bytes()).unwrap_or_default();
            s.save_dir = CString::new(dirs.save.as_os_str().as_encoded_bytes()).unwrap_or_default();
            s.options = dirs.options;
            s.format = PIXEL_0RGB1555;
            s.audio = Vec::with_capacity(8192);
        });
        // SAFETY: libretro.h's order: environment first, then init, then the other callbacks.
        unsafe {
            (self.api.set_environment)(cb_environment);
            (self.api.init)();
            (self.api.set_video_refresh)(cb_video);
            (self.api.set_audio_sample)(cb_sample);
            (self.api.set_audio_sample_batch)(cb_batch);
            (self.api.set_input_poll)(cb_poll);
            (self.api.set_input_state)(cb_state);
        }
        let hw = || with(|s| s.hw_render_asked);
        if hw() {
            self.deinit();
            return Err(Refusal::HwRender);
        }
        let ext = rom.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let in_zip = ext == "zip" && !self.info.extensions.iter().any(|e| e == "zip") && !self.info.block_extract;
        let (path, data): (PathBuf, Option<Vec<u8>>) = if in_zip {
            match read_zip(rom, &self.info.extensions) {
                Ok((name, bytes)) if self.info.need_fullpath => match UnpackedRom::write(&unpack, &name, &bytes) {
                    Ok(t) => {
                        let out = t.file.clone();
                        self.temp_rom = Some(t);
                        (out, None)
                    }
                    Err(e) => {
                        self.deinit();
                        return Err(Refusal::Game(e));
                    }
                },
                // The name the core sees: the game inside, beside the zip (cores look at its extension).
                Ok((name, bytes)) => (rom.with_file_name(name), Some(bytes)),
                Err(e) => {
                    self.deinit();
                    return Err(Refusal::Game(e));
                }
            }
        } else if self.info.need_fullpath {
            (rom.to_path_buf(), None)
        } else {
            let size = rom.metadata().map_or(u64::MAX, |m| m.len());
            if !crate::memory::room(size.saturating_mul(2).saturating_add(12 << 20)) {
                self.deinit();
                return Err(Refusal::Game("Low memory for game and core".into()));
            }
            match pocket_ui::archive::read_bounded(rom, MAX_GAME_IN_RAM.min(size)) {
                Ok(b) => (rom.to_path_buf(), Some(b)),
                Err(e) => {
                    self.deinit();
                    return Err(Refusal::Game(e));
                }
            }
        };
        let cpath = CString::new(path.as_os_str().as_encoded_bytes()).unwrap_or_default();
        let gi = GameInfo {
            path: cpath.as_ptr(),
            data: data.as_ref().map_or(std::ptr::null(), |d| d.as_ptr().cast()),
            size: data.as_ref().map_or(0, Vec::len),
            meta: std::ptr::null(),
        };
        // SAFETY: the game info and its buffers live through the call (RetroArch frees the buffer after it too).
        let ok = unsafe { (self.api.load_game)(&gi) };
        drop(data);
        if !ok || hw() {
            if ok {
                // SAFETY: the game was loaded; unload before deinit.
                unsafe { (self.api.unload_game)() };
            }
            self.deinit();
            self.remove_temp();
            return Err(if hw() { Refusal::HwRender } else { Refusal::LoadFailed });
        }
        self.loaded = true;
        let mut av = AvInfo::default();
        // SAFETY: the core fills the struct.
        unsafe {
            (self.api.get_system_av_info)(&mut av);
            (self.api.set_controller_port_device)(0, DEVICE_JOYPAD);
        }
        // OpenGL asked for late (while the controller was plugged in): refused like an early ask.
        if hw() {
            self.end();
            return Err(Refusal::HwRender);
        }
        let av = AvInfo { geometry: sane_geometry(av.geometry), timing: sane_timing(av.timing) };
        with(|s| s.av = av);
        Ok(av)
    }

    fn deinit(&mut self) {
        // SAFETY: init was called (load's first step).
        unsafe { (self.api.deinit)() };
    }

    fn remove_temp(&mut self) {
        if let Some(t) = self.temp_rom.take() {
            t.remove();
        }
    }

    /// One frame of the game with `pad` held; `show`: the frame's picture is wanted.
    pub fn run(&mut self, pad: u16, show: bool) {
        with(|s| {
            s.pad = pad;
            s.fresh = false;
            s.skip_video = !show;
            s.audio.clear();
        });
        // SAFETY: a loaded game.
        unsafe { (self.api.run)() };
    }

    pub fn reset(&mut self) {
        // SAFETY: a loaded game.
        unsafe { (self.api.reset)() };
    }

    /// Raw save-state byte size reported by the core (`0` when unsupported or over [`MAX_STATE_BYTES`]).
    pub fn serialize_size(&self) -> usize {
        // SAFETY: plain call into a loaded core.
        let n = unsafe { (self.api.serialize_size)() };
        if n > MAX_STATE_BYTES {
            0
        } else {
            n
        }
    }

    /// Serializes the core's state into a caller-owned buffer (zero allocations).
    pub fn serialize_into(&mut self, buf: &mut [u8]) -> bool {
        if buf.is_empty() {
            return false;
        }
        // SAFETY: `buf` has `buf.len()` writable bytes; callers size it from `serialize_size()`.
        unsafe { (self.api.serialize)(buf.as_mut_ptr().cast(), buf.len()) }
    }

    /// The core's state, or None when it has none to give.
    pub fn serialize(&mut self) -> Option<Vec<u8>> {
        let n = self.serialize_size();
        if n == 0 {
            return None;
        }
        let mut buf = vec![0u8; n];
        self.serialize_into(&mut buf).then_some(buf)
    }

    pub fn unserialize(&mut self, data: &[u8]) -> bool {
        // SAFETY: the core reads `data.len()` bytes.
        !data.is_empty() && unsafe { (self.api.unserialize)(data.as_ptr().cast(), data.len()) }
    }

    pub fn memory_size(&self, id: c_uint) -> usize {
        // SAFETY: this is a live core with a loaded game.
        unsafe { (self.api.get_memory_size)(id) }
    }

    /// The core's memory of `id` (`MEMORY_SAVE_RAM`, `MEMORY_RTC`), when it has one ([`core_memory_len`]).
    pub fn memory(&mut self, id: c_uint) -> Option<&mut [u8]> {
        // SAFETY: the core's own buffer of the size it gives, alive while the game is loaded; null, empty and
        // oversized are refused before the slice is made.
        unsafe {
            let n = (self.api.get_memory_size)(id);
            let p = (self.api.get_memory_data)(id);
            let n = core_memory_len(p as usize, n)?;
            Some(std::slice::from_raw_parts_mut(p as *mut u8, n))
        }
    }

    /// The game unloaded and the core ended (the library stays mapped: some cores do not survive a `dlclose`).
    pub fn close(mut self) {
        self.end();
    }

    fn end(&mut self) {
        if self.loaded {
            self.loaded = false;
            // SAFETY: a loaded game, then deinit.
            unsafe { (self.api.unload_game)() };
            self.deinit();
        }
        self.remove_temp();
    }

    #[allow(dead_code)]
    pub fn handle(&self) -> *mut c_void {
        self.lib
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        self.end();
    }
}

/// The game in a zip, for a core that does not read zips: the one file the core takes, unpacked into memory. The
/// entry that would be taken is looked at in the zip's own list first: a link or a folder, more than
/// [`MAX_ZIP_ENTRY`], or the zip and its game together over [`MAX_GAME_IN_RAM`] are refused before anything is read;
/// the unpacking itself stops at [`MAX_ZIP_ENTRY`] whatever the entry claims.
pub fn read_zip(zip: &Path, extensions: &[String]) -> Result<(String, Vec<u8>), String> {
    let wanted: Vec<&str> = extensions.iter().map(String::as_str).collect();
    let zip_len = std::fs::metadata(zip).map_err(|e| e.to_string())?.len();
    let e = pocket_ui::archive::picked_entry(zip, &wanted)?;
    if e.link_or_dir {
        return Err(format!("{} in {} is a link or a folder, not a game", e.name, zip.display()));
    }
    if e.size > MAX_ZIP_ENTRY || zip_len.saturating_add(e.size) > MAX_GAME_IN_RAM {
        return Err(format!("{} unpacks to {} MiB, more than the player reads into memory", zip.display(), e.size >> 20));
    }
    if !crate::memory::room(zip_len + 2 * e.size + (12 << 20)) {
        return Err("Low memory for archive and core".into());
    }
    pocket_ui::archive::extract_rom_capped(zip, &wanted, zip_len, e.size as usize)
}

/// A game file's name out of a zip as one plain file name: the last part of the entry's path, never empty, `.`,
/// `..`, a NUL or longer than a card's file name.
pub fn safe_basename(name: &str) -> Option<&str> {
    let base = name.rsplit(['/', '\\']).next()?;
    (!base.is_empty() && base != "." && base != ".." && !base.contains('\0') && base.len() <= 255).then_some(base)
}

/// A game unpacked for a core that reads its file itself: in a folder of this session's own
/// (`play-tmp/s-<pid>-<n>`, created fresh, never one that was there), the file created new (never over a file, never
/// through a link). Both are removed when the game ends; sessions of players that are gone are cleared at the next
/// start.
#[derive(Debug)]
pub struct UnpackedRom {
    pub dir: PathBuf,
    pub file: PathBuf,
}

/// The file that marks a session folder as the player's own.
pub const SESSION_MARK: &str = ".pocket-mini-session";

static UNPACK_SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `p` is a real folder (no link) or nothing yet.
fn plain_dir_or_missing(p: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => Err(format!("{} is a link", p.display())),
        Ok(m) if !m.is_dir() => Err(format!("{} is not a folder", p.display())),
        _ => Ok(()),
    }
}

impl UnpackedRom {
    pub fn write(root: &Path, name: &str, bytes: &[u8]) -> Result<UnpackedRom, String> {
        let base = safe_basename(name).ok_or_else(|| format!("{name:?} is not a file name to unpack to"))?;
        if let Some(parent) = root.parent() {
            plain_dir_or_missing(parent)?;
        }
        plain_dir_or_missing(root)?;
        std::fs::create_dir_all(root).map_err(|e| format!("{}: {e}", root.display()))?;
        plain_dir_or_missing(root)?;
        Self::clear_gone(root);
        let pid = std::process::id();
        let dir = loop {
            let n = UNPACK_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n > 10_000 {
                return Err(format!("no free folder in {}", root.display()));
            }
            let d = root.join(format!("s-{pid}-{n}"));
            match std::fs::create_dir(&d) {
                Ok(()) => break d,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", d.display())),
            }
        };
        // The folder's mark of origin: the only folders a later start clears are ones that carry it.
        if let Err(e) = super::saves::create_exclusive(&dir.join(SESSION_MARK)) {
            let _ = std::fs::remove_dir(&dir);
            return Err(format!("{}: {e}", dir.display()));
        }
        let file = dir.join(base);
        let written = super::saves::create_exclusive(&file).and_then(|mut f| {
            use std::io::Write;
            f.write_all(bytes)
        });
        let t = UnpackedRom { dir, file };
        if let Err(e) = written {
            let msg = format!("{}: {e}", t.file.display());
            t.remove();
            return Err(msg);
        }
        Ok(t)
    }

    /// The file, the folder's mark and this session's folder.
    pub fn remove(self) {
        let _ = std::fs::remove_file(&self.file);
        let _ = std::fs::remove_file(self.dir.join(SESSION_MARK));
        let _ = std::fs::remove_dir(&self.dir);
    }

    /// The process id in a session folder's name, exactly `s-<pid>-<digits>`.
    pub fn session_pid(name: &str) -> Option<u32> {
        let (pid, n) = name.strip_prefix("s-")?.split_once('-')?;
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        (digits(pid) && digits(n)).then(|| pid.parse().ok()).flatten()
    }

    /// Session folders of players no longer running (a core that fell over), their games removed: only a real folder
    /// (no link) named exactly `s-<pid>-<digits>` that carries our mark ([`SESSION_MARK`], a plain file), of a
    /// process that is gone. Anything else in the folder stays.
    fn clear_gone(root: &Path) {
        if !Path::new("/proc/self").exists() {
            return;
        }
        let Ok(rd) = std::fs::read_dir(root) else { return };
        let me = std::process::id();
        for e in rd.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(Self::session_pid) else { continue };
            if pid == me || Path::new("/proc").join(pid.to_string()).exists() {
                continue;
            }
            let path = e.path();
            let real_dir = std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_dir());
            let ours = std::fs::symlink_metadata(path.join(SESSION_MARK)).is_ok_and(|m| m.file_type().is_file());
            if real_dir && ours {
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }
}
