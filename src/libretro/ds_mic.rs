//! DSperate opens libretro microphone v1 when a game first samples the mic.
//! One virtual input for player one. No audio device or recording permission.
use super::{c_uint, c_void, joypad, SHARED};

pub(super) const GET_INTERFACE: c_uint = 75 | 0x10000;
type Handle = *mut c_void;

// The core owns neither the handle nor the state. State resets with the loaded game.
static HANDLE: u8 = 0;
fn handle() -> Handle { std::ptr::addr_of!(HANDLE).cast_mut().cast() }

#[repr(C)]
struct Interface {
    version: c_uint,
    open: unsafe extern "C" fn(*const c_uint) -> Handle,
    close: extern "C" fn(Handle),
    params: unsafe extern "C" fn(Handle, *mut c_uint) -> bool,
    set: extern "C" fn(Handle, bool) -> bool,
    get: extern "C" fn(Handle) -> bool,
    read: unsafe extern "C" fn(Handle, *mut i16, usize) -> i32,
}

#[derive(Default)]
pub(super) struct Mic {
    rate: u32,
    enabled: bool,
    seed: u32,
}

/// The core initializes only the version field before requesting the interface.
pub(super) unsafe fn provide(data: *mut c_void) -> bool {
    if data.is_null() || data.cast::<c_uint>().read() != 1 { return false; }
    data.cast::<Interface>().write(Interface { version: 1, open, close, params, set, get, read });
    true
}

unsafe extern "C" fn open(params: *const c_uint) -> Handle {
    let rate = if params.is_null() { 48000 } else { *params };
    SHARED.with_borrow_mut(|s| {
        let Some(mic) = s.mic.as_mut().filter(|m| m.rate == 0) else { return std::ptr::null_mut() };
        *mic = Mic { rate: if rate == 0 { 48000 } else { rate }, enabled: false, seed: 0xabc123 };
        handle()
    })
}

fn with_mic<T>(h: Handle, f: impl FnOnce(&mut Mic, bool) -> T) -> Option<T> {
    if h != handle() { return None; }
    SHARED.with_borrow_mut(|s| {
        let held = s.buttons & (1 << joypad::L3) != 0;
        s.mic.as_mut().filter(|m| m.rate != 0).map(|m| f(m, held))
    })
}

extern "C" fn close(h: Handle) {
    with_mic(h, |m, _| *m = Mic::default());
}

unsafe extern "C" fn params(h: Handle, out: *mut c_uint) -> bool {
    !out.is_null() && with_mic(h, |m, _| *out = m.rate).is_some()
}

extern "C" fn set(h: Handle, enabled: bool) -> bool {
    with_mic(h, |m, _| m.enabled = enabled).is_some()
}

extern "C" fn get(h: Handle) -> bool {
    with_mic(h, |m, _| m.enabled).unwrap_or(false)
}

unsafe extern "C" fn read(h: Handle, out: *mut i16, count: usize) -> i32 {
    if out.is_null() || count > isize::MAX as usize / 2 || count > i32::MAX as usize { return -1; }
    with_mic(h, |m, held| {
        if !m.enabled { return -1; }
        // DSperate requests a whole frame of signed mono PCM at once.
        if held {
            let mut x = m.seed;
            for i in 0..count {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                out.add(i).write((x as i16) / 2);
            }
            m.seed = x;
        } else {
            out.write_bytes(0, count);
        }
        count as i32
    }).unwrap_or(-1)
}
