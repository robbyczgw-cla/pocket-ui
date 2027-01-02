//! The engine's C interface, field for field as in its header `pocketmedia.h`.

use std::ffi::{c_char, c_int, c_void};

pub const PM_ABI: u32 = 1;
/// `pocket_media_api` answers this as well when H.265 is among what the engine plays. One that doesn't play it answers NULL,
/// as to every other number. Only a caller that has asked gets H.265 opened and [`PM_ERR_SIZE`].
pub const PM_ASK_HEVC: u32 = 0x4845_5643;

/// The kind of system an engine for this build has to be made for.
pub const TARGET: &str = if cfg!(target_arch = "aarch64") { "linux-aarch64-glibc2.17" } else { "linux-x86_64-glibc2.17" };

pub const PM_OK: c_int = 0;
pub const PM_FULL: c_int = 1;
pub const PM_AGAIN: c_int = 2;
pub const PM_EOF: c_int = 3;
pub const PM_ERR_ARG: c_int = -1;
pub const PM_ERR_FORMAT: c_int = -2;
pub const PM_ERR_STREAMS: c_int = -3;
pub const PM_ERR_LIMIT: c_int = -4;
pub const PM_ERR_MEMORY: c_int = -5;
pub const PM_ERR_DECODE: c_int = -6;
pub const PM_ERR_SPACE: c_int = -7;
pub const PM_ERR_NONE: c_int = -8;
/// The picture is wider or higher than the engine takes.
pub const PM_ERR_SIZE: c_int = -9;
/// Not the engine's: the worker's own words for a file the engine refused (`codec`). The picture is AV1, or the sound DTS, or the
/// picture is H.265 and this engine plays none.
pub const PM_NO_VIDEO_CODEC: c_int = -100;
pub const PM_NO_SOUND_CODEC: c_int = -101;
pub const PM_NO_HEVC: c_int = -102;

/// The engine's own limits. An app may ask for less, never for more.
pub const MAX_STREAMS: u32 = 16;
pub const MAX_CHAPTERS: u32 = 512;
pub const MAX_W: u32 = 1920;
pub const MAX_H: u32 = 1088;
pub const MAX_CHANNELS: u32 = 8;
pub const MAX_RATE: u32 = 192_000;
/// The longest text of one subtitle or chapter, with its closing zero.
pub const MAX_TEXT: usize = 2048;

/// Opaque: only the engine looks inside.
#[repr(C)]
pub struct PmSession {
    _private: [u8; 0],
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PmFrame {
    pub size: u32,
    pub pts_us: i64,
    pub dur_us: i64,
    pub w: u32,
    pub h: u32,
    pub pitch: u32,
    pub sar_num: u32,
    pub sar_den: u32,
    pub flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PmPcm {
    pub size: u32,
    pub pts_us: i64,
    pub frames: u32,
    pub flags: u32,
}

#[repr(C)]
pub struct PmIo {
    pub size: u32,
    pub ctx: *mut c_void,
    pub length: i64,
    pub read_at: Option<unsafe extern "C" fn(*mut c_void, i64, *mut u8, u32) -> i32>,
}

/// 0 in any field: the engine's own limit.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PmLimits {
    pub size: u32,
    pub max_streams: u32,
    pub max_chapters: u32,
    pub max_w: u32,
    pub max_h: u32,
    pub max_channels: u32,
    pub max_rate: u32,
    pub max_probe: u32,
    pub max_packet: u32,
    pub threads: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PmInfo {
    pub size: u32,
    pub dur_us: i64,
    pub n_audio: u32,
    pub n_text: u32,
    pub n_chapters: u32,
    pub w: u32,
    pub h: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub rate: u32,
    pub channels: u32,
    pub cover_w: u32,
    pub cover_h: u32,
    pub format: [u8; 40],
    pub vcodec: [u8; 16],
    pub acodec: [u8; 16],
    pub ccodec: [u8; 16],
    pub title: [u8; 256],
    pub artist: [u8; 256],
}

/// The twelve calls. All of a session's calls come from one thread.
#[repr(C)]
pub struct PmApi {
    pub abi: u32,
    pub size: u32,
    pub open: Option<unsafe extern "C" fn(*const PmIo, *const PmLimits, u32, *mut *mut PmSession) -> c_int>,
    pub info: Option<unsafe extern "C" fn(*mut PmSession, *mut PmInfo) -> c_int>,
    pub chapter: Option<unsafe extern "C" fn(*mut PmSession, u32, *mut c_char, u32, *mut i64) -> c_int>,
    pub pump: Option<unsafe extern "C" fn(*mut PmSession) -> c_int>,
    pub video: Option<unsafe extern "C" fn(*mut PmSession, *mut u8, u32, u32, *mut PmFrame) -> c_int>,
    pub audio: Option<unsafe extern "C" fn(*mut PmSession, *mut i16, u32, *mut PmPcm) -> c_int>,
    pub text: Option<unsafe extern "C" fn(*mut PmSession, *mut c_char, u32, *mut i64, *mut i64) -> c_int>,
    pub seek: Option<unsafe extern "C" fn(*mut PmSession, i64) -> c_int>,
    pub select: Option<unsafe extern "C" fn(*mut PmSession, c_int, c_int) -> c_int>,
    pub load: Option<unsafe extern "C" fn(*mut PmSession, c_int) -> c_int>,
    pub still: Option<unsafe extern "C" fn(*mut PmSession, i64, *mut u8, u32, *mut PmFrame) -> c_int>,
    pub close: Option<unsafe extern "C" fn(*mut PmSession)>,
}

/// `pocket_media_api`, the engine's only export.
pub type GetApi = unsafe extern "C" fn(u32) -> *const PmApi;

/// `size` as the first field of a structure that goes to the engine.
pub const fn size_of_u32<T>() -> u32 {
    size_of::<T>() as u32
}

/// Whether this engine plays H.265 ([`PM_ASK_HEVC`]).
///
/// # Safety
/// As for [`checked_api`].
pub unsafe fn plays_hevc(get: GetApi) -> bool {
    // SAFETY: the caller's word for `get`; nothing is read through the answer.
    !unsafe { get(PM_ASK_HEVC) }.is_null()
}

/// The calls of an engine that speaks exactly this interface, with none of them missing.
///
/// # Safety
/// `get` has to be `pocket_media_api` of a loaded engine that is never unloaded.
pub unsafe fn checked_api(get: GetApi) -> Option<&'static PmApi> {
    // SAFETY: the engine returns NULL or a table that lives as long as the engine. `abi` and `size` come first in it, so they
    // can be read before the rest is known to be there.
    let api = unsafe {
        let api = get(PM_ABI);
        if api.is_null() || (*api).abi != PM_ABI || (*api).size != size_of_u32::<PmApi>() {
            return None;
        }
        &*api
    };
    // An engine that says yes to everything has not understood the question.
    // SAFETY: as above.
    if !unsafe { get(PM_ABI + 1) }.is_null() {
        return None;
    }
    let complete = api.open.is_some() && api.info.is_some() && api.chapter.is_some() && api.pump.is_some()
        && api.video.is_some() && api.audio.is_some() && api.text.is_some() && api.seek.is_some()
        && api.select.is_some() && api.load.is_some() && api.still.is_some() && api.close.is_some();
    complete.then_some(api)
}

/// What the engine says no with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Argument,
    Format,
    Streams,
    Limit,
    Memory,
    Decode,
    Space,
    /// There is no such track, picture or text.
    Nothing,
    /// The picture is AV1.
    VideoCodec,
    /// The sound is DTS.
    SoundCodec,
    /// The picture is H.265 and the engine plays none.
    NoHevc,
    /// The picture is larger than the engine takes, or an H.265 one larger than this device keeps up with.
    TooLarge,
}

impl Refusal {
    /// `None` for a number the interface doesn't know.
    pub fn from_code(rc: i32) -> Option<Refusal> {
        Some(match rc {
            PM_ERR_ARG => Refusal::Argument,
            PM_ERR_FORMAT => Refusal::Format,
            PM_ERR_STREAMS => Refusal::Streams,
            PM_ERR_LIMIT => Refusal::Limit,
            PM_ERR_MEMORY => Refusal::Memory,
            PM_ERR_DECODE => Refusal::Decode,
            PM_ERR_SPACE => Refusal::Space,
            PM_ERR_NONE => Refusal::Nothing,
            PM_ERR_SIZE => Refusal::TooLarge,
            PM_NO_VIDEO_CODEC => Refusal::VideoCodec,
            PM_NO_SOUND_CODEC => Refusal::SoundCodec,
            PM_NO_HEVC => Refusal::NoHevc,
            _ => return None,
        })
    }

    /// The file is of a kind the engine doesn't play. Which of the two codes comes depends on how far the engine got
    /// before it noticed (H.263 is refused with either), so they mean the same.
    pub fn unsupported(self) -> bool {
        matches!(self, Refusal::Format | Refusal::Limit | Refusal::VideoCodec | Refusal::SoundCodec | Refusal::NoHevc | Refusal::TooLarge)
    }
}
