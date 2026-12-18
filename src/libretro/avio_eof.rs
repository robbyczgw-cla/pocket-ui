//! FFmpeg's read callbacks for cores linked against the system's FFmpeg: a read of 0 bytes ends the stream again.
//!
//! A core that plays movies through libavformat hands it a `read_packet` callback (`avio_alloc_context`). Up to FFmpeg 5
//! a callback returning 0 meant "end of stream". From FFmpeg 6 on only `AVERROR_EOF` ends it: 0 counts as "no bytes this
//! time", and the demuxer's resync loop (`avio_r8` under `av_read_frame`) asks again, forever. PPSSPP's
//! `MediaEngine::MpegReadbuffer` still returns 0 once a PSP movie's queue is empty; its own bundled FFmpeg is old enough
//! for that, but a PPSSPP core built against a newer system FFmpeg (`libavformat.so.61`) spins one CPU at 100 % at the
//! end of `.PMF` movies, and the game never goes on (the emulation thread waits inside `av_read_frame` for good).
//!
//! After loading a core, [`install`] points the core's own imports of `avio_alloc_context` (its GOT slots, nothing
//! else in the process) at one of a few fixed `alloc_at` functions, one per loaded core, each calling the
//! `avio_alloc_context` that core's own libraries resolve. That one creates the context with a fixed `read_at`
//! function in front of the core's read callback: it turns a 0 into `AVERROR_EOF` and passes everything else through
//! unchanged. That is exactly what the old FFmpeg did with a 0, and what the newer one documents as the callback's
//! contract, so it is right for every FFmpeg version and every core; a core with FFmpeg built in has no import and is
//! left alone.
//!
//! Each `read_at` function stands for exactly one of the core's callbacks and hands FFmpeg's `opaque` through as it
//! is, so contexts never share a lookup key: two contexts with the same `opaque` (even null) and different callbacks
//! each read through their own callback, and contexts with the same callback share its function. A failed allocation
//! gives back only a function it took itself. The [`Installed`] guard lives as long as the core: on unload it frees
//! the core's `alloc_at` function and every `read_at` function the core took, so nothing points into an unloaded
//! library and the tables never grow.
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// FFmpeg's `AVERROR_EOF`: `-MKTAG('E', 'O', 'F', ' ')`.
pub const AVERROR_EOF: c_int = -(i32::from_le_bytes(*b"EOF ") as c_int);

type ReadPacket = unsafe extern "C" fn(*mut c_void, *mut u8, c_int) -> c_int;
type AllocContext = unsafe extern "C" fn(*mut u8, c_int, c_int, *mut c_void, Option<ReadPacket>, *mut c_void, *mut c_void) -> *mut c_void;

const NAME: &[u8] = b"avio_alloc_context";
/// Cores loaded at the same time that import `avio_alloc_context` (one at a time in practice).
const CORES: usize = 4;
/// Distinct read callbacks across those cores (a core has one or two).
const READS: usize = 16;

#[allow(clippy::declare_interior_mutable_const)]
const FREE: AtomicUsize = AtomicUsize::new(0);
/// The real `avio_alloc_context` for each `alloc_at` function (0: free).
static REAL: [AtomicUsize; CORES] = [FREE; CORES];
/// The core's read callback behind each `read_at` function (0: free).
static READ: [AtomicUsize; READS] = [FREE; READS];

/// Who holds which function: taken and given back only under this lock; the hot paths read the atomics above.
struct Table {
    /// [`Installed`] guards per `alloc_at` function (the same library loaded twice shares one).
    core_users: [usize; CORES],
    /// The `alloc_at` function that took each `read_at` function.
    read_owner: [Option<usize>; READS],
    /// Contexts created with each `read_at` function (and allocations still under way).
    read_users: [usize; READS],
}
static TABLE: Mutex<Table> = Mutex::new(Table { core_users: [0; CORES], read_owner: [None; READS], read_users: [0; READS] });

fn table() -> std::sync::MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// What [`read_at`] makes of a core's return value.
pub fn eof_for_empty(n: c_int) -> c_int {
    if n == 0 { AVERROR_EOF } else { n }
}

/// The callback FFmpeg gets: the core's own behind function `I`, with a 0 turned into `AVERROR_EOF`.
unsafe extern "C" fn read_at<const I: usize>(opaque: *mut c_void, buf: *mut u8, size: c_int) -> c_int {
    let read = READ[I].load(Ordering::Acquire);
    if read == 0 {
        return AVERROR_EOF; // only after the core unloaded
    }
    // SAFETY: READ[I] holds a read callback of a loaded core, called with the arguments FFmpeg gave for it.
    eof_for_empty(unsafe { std::mem::transmute::<usize, ReadPacket>(read)(opaque, buf, size) })
}

/// The `avio_alloc_context` a core imports: the real one its libraries resolve, with a `read_at` in front.
unsafe extern "C" fn alloc_at<const C: usize>(
    buffer: *mut u8, size: c_int, write_flag: c_int, opaque: *mut c_void, read: Option<ReadPacket>, write: *mut c_void, seek: *mut c_void,
) -> *mut c_void {
    let real = REAL[C].load(Ordering::Acquire);
    if real == 0 {
        return std::ptr::null_mut();
    }
    // SAFETY: REAL[C] holds the address of the core's real avio_alloc_context, which has this signature.
    let real: AllocContext = unsafe { std::mem::transmute::<usize, AllocContext>(real) };
    let Some(read) = read else {
        // SAFETY: the core's own arguments.
        return unsafe { real(buffer, size, write_flag, opaque, None, write, seek) };
    };
    let slot = take_read(C, read as usize);
    // No function free: the core's callback goes in as it is (the old behaviour), never over another context's.
    let front = slot.map_or(read, |i| READ_FNS[i]);
    // SAFETY: the core's own arguments, with only the read callback put in front.
    let ctx = unsafe { real(buffer, size, write_flag, opaque, Some(front), write, seek) };
    if ctx.is_null() {
        if let Some(i) = slot {
            give_back_read(i);
        }
    }
    ctx
}

macro_rules! fns {
    ($f:ident, $t:ty; $($i:literal)*) => { [$($f::<$i> as $t),*] };
}
const READ_FNS: [ReadPacket; READS] = fns!(read_at, ReadPacket; 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
const ALLOC_FNS: [AllocContext; CORES] = fns!(alloc_at, AllocContext; 0 1 2 3);

/// The `read_at` function for core `c`'s callback `read`: the one it already has, else a free one.
fn take_read(c: usize, read: usize) -> Option<usize> {
    let mut t = table();
    let i = (0..READS)
        .find(|&i| t.read_owner[i] == Some(c) && READ[i].load(Ordering::Relaxed) == read)
        .or_else(|| (0..READS).find(|&i| t.read_owner[i].is_none()))?;
    if t.read_owner[i].is_none() {
        t.read_owner[i] = Some(c);
        READ[i].store(read, Ordering::Release);
    }
    t.read_users[i] += 1;
    Some(i)
}

/// An allocation with `read_at` function `i` failed: frees it when nothing else uses it.
fn give_back_read(i: usize) {
    let mut t = table();
    t.read_users[i] = t.read_users[i].saturating_sub(1);
    if t.read_users[i] == 0 {
        t.read_owner[i] = None;
        READ[i].store(0, Ordering::Release);
    }
}

/// Drops the core's hold on its `alloc_at` function; the last one frees it and every `read_at` function it took.
fn release_core(c: usize) {
    let mut t = table();
    t.core_users[c] = t.core_users[c].saturating_sub(1);
    if t.core_users[c] > 0 {
        return;
    }
    REAL[c].store(0, Ordering::Release);
    for i in 0..READS {
        if t.read_owner[i] == Some(c) {
            t.read_owner[i] = None;
            t.read_users[i] = 0;
            READ[i].store(0, Ordering::Release);
        }
    }
}

/// What [`install`] did to a core; keep it as long as the core is loaded (dropping it frees what the core took).
#[must_use]
pub struct Installed {
    core: Option<usize>,
    /// How many of the core's imports point at the replacement (0: the core does not import it, nothing changed).
    pub imports: usize,
}

impl Drop for Installed {
    fn drop(&mut self) {
        if let Some(c) = self.core.take() {
            release_core(c);
        }
    }
}

/// Points the core's imports of `avio_alloc_context` at an `alloc_at` function of its own. `inside` is an address in
/// the core (one of its functions), `real` the address the core's libraries give for `avio_alloc_context` (`None`
/// when it links no libavformat). Nothing is taken unless an import was rewritten.
pub fn install(inside: usize, real: Option<usize>) -> Installed {
    // SAFETY: the core is loaded and mapped; only its own, checked GOT slots for this symbol are written.
    unsafe { install_with(inside, real, got::mprotect) }
}

unsafe fn install_with(inside: usize, real: Option<usize>, protect: got::Protect) -> Installed {
    let none = Installed { core: None, imports: 0 };
    let Some(real) = real.filter(|r| *r != 0 && !ALLOC_FNS.iter().any(|f| *f as usize == *r)) else { return none };
    let patching = got::lock();
    // SAFETY: as in `install`.
    let slots = unsafe { got::imports_of(inside, NAME) };
    if slots.is_empty() {
        return none;
    }
    // SAFETY: checked GOT slots of the loaded core (aligned, inside a writable segment).
    let current: Vec<usize> = slots.iter().map(|s| unsafe { (s.addr as *const usize).read_volatile() }).collect();
    let mut t = table();
    // The same library loaded again (its GOT already points at a live `alloc_at`): both share it.
    let shared = (0..CORES).find(|&c| t.core_users[c] > 0 && current.contains(&(ALLOC_FNS[c] as usize)));
    let c = match shared.or_else(|| (0..CORES).find(|&c| t.core_users[c] == 0)) {
        Some(c) => c,
        None => {
            eprintln!("[core] system FFmpeg: no room for another core's movie reads, left as it is");
            return none;
        }
    };
    if t.core_users[c] == 0 {
        REAL[c].store(real, Ordering::Release);
    }
    t.core_users[c] += 1;
    drop(t);
    let to = ALLOC_FNS[c] as usize;
    let mut n = 0;
    for (slot, now) in slots.iter().zip(current) {
        // SAFETY: as above; `patching` serializes every GOT write and page protection change.
        if now == to || unsafe { got::write(&patching, slot, to, protect) } {
            n += 1;
        }
    }
    if n == 0 {
        release_core(c);
        return none;
    }
    Installed { core: Some(c), imports: n }
}

/// `alloc_at` functions and `read_at` functions in use, for tests.
#[cfg(test)]
fn in_use() -> (usize, usize) {
    let t = table();
    (t.core_users.iter().filter(|u| **u > 0).count(), t.read_owner.iter().filter(|o| o.is_some()).count())
}

#[cfg(all(target_os = "linux", target_pointer_width = "64", target_env = "gnu"))]
mod got {
    use std::ffi::{c_int, c_void};
    use std::mem::{align_of, size_of};
    use std::sync::{Mutex, MutexGuard};

    #[repr(C)]
    pub(super) struct Dyn {
        pub tag: i64,
        pub val: u64,
    }
    #[repr(C)]
    pub(super) struct Rela {
        pub offset: u64,
        pub info: u64,
        pub addend: i64,
    }
    #[repr(C)]
    pub(super) struct Sym {
        pub name: u32,
        pub info: u8,
        pub other: u8,
        pub shndx: u16,
        pub value: u64,
        pub size: u64,
    }
    pub(super) const DT_NULL: i64 = 0;
    pub(super) const DT_PLTRELSZ: i64 = 2;
    pub(super) const DT_STRTAB: i64 = 5;
    pub(super) const DT_SYMTAB: i64 = 6;
    pub(super) const DT_RELA: i64 = 7;
    pub(super) const DT_RELASZ: i64 = 8;
    pub(super) const DT_RELAENT: i64 = 9;
    pub(super) const DT_STRSZ: i64 = 10;
    pub(super) const DT_SYMENT: i64 = 11;
    pub(super) const DT_PLTREL: i64 = 20;
    pub(super) const DT_JMPREL: i64 = 23;
    const PT_GNU_RELRO: u32 = 0x6474e552;
    const PF_W: u32 = 2;
    #[cfg(target_arch = "x86_64")]
    pub(super) const SLOTS: [u32; 2] = [6, 7]; // R_X86_64_GLOB_DAT, JUMP_SLOT
    #[cfg(target_arch = "aarch64")]
    pub(super) const SLOTS: [u32; 2] = [1025, 1026]; // R_AARCH64_GLOB_DAT, JUMP_SLOT
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    pub(super) const SLOTS: [u32; 0] = [];

    /// A loaded segment: `start..end` is mapped.
    pub(super) struct Load {
        pub start: u64,
        pub end: u64,
        pub writable: bool,
    }

    /// The loaded object holding an address, as its program headers describe it.
    pub(super) struct Image {
        pub base: u64,
        pub loads: Vec<Load>,
        /// The dynamic section: address and size in bytes.
        pub dynamic: Option<(u64, u64)>,
        /// The pages the loader made read-only after relocating.
        pub relro: (u64, u64),
    }

    /// A GOT slot to rewrite, and whether its page is read-only (RELRO).
    pub(super) struct Slot {
        pub addr: usize,
        pub relro: bool,
    }

    impl Image {
        /// `len` bytes at `at`, aligned to `align`, inside one loaded segment (writable if asked).
        fn holds(&self, at: u64, len: u64, align: u64, writable: bool) -> bool {
            let Some(end) = at.checked_add(len) else { return false };
            at % align == 0 && self.loads.iter().any(|l| at >= l.start && end <= l.end && (l.writable || !writable))
        }

        fn page_relro(&self, at: u64, page: u64) -> bool {
            let start = at & !(page - 1);
            start >= self.relro.0 & !(page - 1) && start < self.relro.1 & !(page - 1)
        }
    }

    struct Search {
        inside: u64,
        image: Option<Image>,
    }

    unsafe extern "C" fn find(info: *mut libc::dl_phdr_info, _: libc::size_t, out: *mut libc::c_void) -> libc::c_int {
        // SAFETY: the loader hands a valid info whose phdrs are mapped; `out` is our Search.
        unsafe {
            let info = &*info;
            let out = &mut *(out as *mut Search);
            if info.dlpi_phdr.is_null() {
                return 0;
            }
            let phdrs = std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum as usize);
            let base = info.dlpi_addr;
            let mut image = Image { base, loads: Vec::new(), dynamic: None, relro: (0, 0) };
            for p in phdrs {
                let Some(start) = base.checked_add(p.p_vaddr) else { continue };
                let Some(end) = start.checked_add(p.p_memsz) else { continue };
                match p.p_type {
                    libc::PT_LOAD => image.loads.push(Load { start, end, writable: p.p_flags & PF_W != 0 }),
                    libc::PT_DYNAMIC => image.dynamic = Some((start, p.p_memsz)),
                    PT_GNU_RELRO => image.relro = (start, end),
                    _ => {}
                }
            }
            if !image.loads.iter().any(|l| (l.start..l.end).contains(&out.inside)) {
                return 0;
            }
            out.image = Some(image);
            1
        }
    }

    /// The checked GOT slots of the object holding `inside` that import `name`.
    pub(super) unsafe fn imports_of(inside: usize, name: &[u8]) -> Vec<Slot> {
        let mut search = Search { inside: inside as u64, image: None };
        // SAFETY: `find` only reads the loader's program headers.
        unsafe { libc::dl_iterate_phdr(Some(find), &mut search as *mut _ as *mut libc::c_void) };
        match search.image {
            // SAFETY: the image describes a loaded object; `imports` checks every read against its segments.
            Some(image) => unsafe { imports(&image, name, page_size()) },
            None => Vec::new(),
        }
    }

    fn page_size() -> u64 {
        // SAFETY: plain sysconf.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page > 0 && (page as u64).is_power_of_two() { page as u64 } else { 4096 }
    }

    /// The GOT slots of `image` that import `name` (undefined there). Every table, entry, symbol, name and slot is
    /// checked against the loaded segments before it is read; anything inconsistent gives no slots at all.
    pub(super) unsafe fn imports(image: &Image, name: &[u8], page: u64) -> Vec<Slot> {
        // SAFETY (whole function): every pointer read below was checked with `image.holds` first.
        unsafe {
            let none = Vec::new;
            let Some((dynamic, dynsz)) = image.dynamic else { return none() };
            let word = align_of::<u64>() as u64;
            let dsz = size_of::<Dyn>() as u64;
            if dynsz < dsz || !image.holds(dynamic, dynsz - dynsz % dsz, word, false) {
                return none();
            }
            let base = image.base;
            // glibc has relocated the dynamic section's pointers on these targets; a value below the base is an offset.
            let at = |v: u64| if v < base { v.checked_add(base) } else { Some(v) };
            let (mut strtab, mut symtab, mut rela, mut jmprel) = (None, None, None, None);
            let (mut strsz, mut relasz, mut pltrelsz) = (0, 0, 0);
            let mut ended = false;
            for k in 0..dynsz / dsz {
                let d = &*((dynamic + k * dsz) as *const Dyn);
                let v = d.val;
                match d.tag {
                    DT_NULL => {
                        ended = true;
                        break;
                    }
                    DT_STRTAB => strtab = at(v),
                    DT_SYMTAB => symtab = at(v),
                    DT_RELA => rela = at(v),
                    DT_JMPREL => jmprel = at(v),
                    DT_STRSZ => strsz = v,
                    DT_RELASZ => relasz = v,
                    DT_PLTRELSZ => pltrelsz = v,
                    DT_SYMENT if v != size_of::<Sym>() as u64 => return none(),
                    DT_RELAENT if v != size_of::<Rela>() as u64 => return none(),
                    DT_PLTREL if v as i64 != DT_RELA => return none(),
                    _ => {}
                }
            }
            let (true, Some(strtab), Some(symtab)) = (ended, strtab, symtab) else { return none() };
            if strsz == 0 || !image.holds(strtab, strsz, 1, false) || !image.holds(symtab, size_of::<Sym>() as u64, word, false) {
                return none();
            }
            let strings = std::slice::from_raw_parts(strtab as *const u8, strsz as usize);
            let rsz = size_of::<Rela>() as u64;
            let mut tables = Vec::new();
            for (table, size) in [(rela, relasz), (jmprel, pltrelsz)] {
                let Some(table) = table else { continue };
                if size == 0 {
                    continue;
                }
                if size % rsz != 0 || !image.holds(table, size, word, false) {
                    return none();
                }
                tables.push(std::slice::from_raw_parts(table as *const Rela, (size / rsz) as usize));
            }
            let mut slots = Vec::new();
            for r in tables.into_iter().flatten() {
                if !SLOTS.contains(&(r.info as u32)) {
                    continue;
                }
                let index = r.info >> 32;
                let Some(sym) = index.checked_mul(size_of::<Sym>() as u64).and_then(|o| symtab.checked_add(o)) else { return none() };
                // The symbol table ends where its segment ends, and before the string table when that follows it.
                if !image.holds(sym, size_of::<Sym>() as u64, word, false) || (strtab > symtab && sym + size_of::<Sym>() as u64 > strtab) {
                    return none();
                }
                let sym = &*(sym as *const Sym);
                let Some(rest) = strings.get(sym.name as usize..) else { return none() };
                let Some(len) = rest.iter().position(|b| *b == 0) else { return none() };
                if sym.shndx != 0 || &rest[..len] != name {
                    continue; // defined in the object itself (FFmpeg built in), or another symbol
                }
                let Some(slot) = base.checked_add(r.offset) else { return none() };
                if !image.holds(slot, size_of::<usize>() as u64, align_of::<usize>() as u64, true) {
                    return none();
                }
                slots.push(Slot { addr: slot as usize, relro: image.page_relro(slot, page) });
            }
            slots
        }
    }

    /// Changes a page's protection, as `mprotect` (tests hand in their own).
    pub(super) type Protect = unsafe fn(*mut c_void, usize, c_int) -> c_int;

    pub(super) unsafe fn mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int {
        // SAFETY: the caller's page.
        unsafe { libc::mprotect(at, len, prot) }
    }

    /// Serializes every GOT write with its page's protection changes: two cores loading at once must not make a
    /// shared page read-only while the other still writes it.
    static PATCHING: Mutex<()> = Mutex::new(());

    pub(super) fn lock() -> MutexGuard<'static, ()> {
        PATCHING.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes `to` into `slot`, opening a read-only page for the write only. Fails (and leaves the slot as it was)
    /// when the page can't be opened or can't be made read-only again.
    pub(super) unsafe fn write(_patching: &MutexGuard<'static, ()>, slot: &Slot, to: usize, protect: Protect) -> bool {
        let page = page_size() as usize;
        let start = (slot.addr & !(page - 1)) as *mut c_void;
        let ptr = slot.addr as *mut usize;
        // SAFETY: a checked, aligned GOT slot inside a writable segment; RELRO pages are opened first.
        unsafe {
            if slot.relro && protect(start, page, libc::PROT_READ | libc::PROT_WRITE) != 0 {
                return false;
            }
            let was = ptr.read_volatile();
            ptr.write_volatile(to);
            if slot.relro && protect(start, page, libc::PROT_READ) != 0 {
                ptr.write_volatile(was);
                eprintln!("[core] system FFmpeg: a GOT page stayed writable (mprotect failed), import left as it was");
                return false;
            }
        }
        true
    }
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64", target_env = "gnu")))]
mod got {
    use std::ffi::{c_int, c_void};
    use std::sync::{Mutex, MutexGuard};

    pub(super) struct Slot {
        pub addr: usize,
    }
    pub(super) type Protect = unsafe fn(*mut c_void, usize, c_int) -> c_int;
    pub(super) unsafe fn mprotect(_: *mut c_void, _: usize, _: c_int) -> c_int {
        -1
    }
    static PATCHING: Mutex<()> = Mutex::new(());
    pub(super) fn lock() -> MutexGuard<'static, ()> {
        PATCHING.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(super) unsafe fn imports_of(_: usize, _: &[u8]) -> Vec<Slot> {
        Vec::new()
    }
    pub(super) unsafe fn write(_: &MutexGuard<'static, ()>, _: &Slot, _: usize, _: Protect) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::ffi::c_long;

    /// A stand-in for libavformat with FFmpeg 6+'s rule: only a negative read (AVERROR_EOF or an error) ends the stream;
    /// a read of 0 bytes is asked again, as `avio_r8`'s resync loop does. `stub_drain` gives up after `limit` reads.
    /// Every context is its own allocation; `stub_fail_next` makes the next allocation fail, as FFmpeg's does when out
    /// of memory.
    const AVFORMAT: &str = r#"
#include <stdlib.h>
typedef int (*rp_t)(void *, unsigned char *, int);
struct ctx { rp_t read; void *opaque; int ended; };
static int fail_next;
void stub_fail_next(void) { fail_next = 1; }
void *avio_alloc_context(unsigned char *b, int size, int w, void *opaque, rp_t read, void *wr, void *seek) {
    if (fail_next) { fail_next = 0; return 0; }
    struct ctx *c = calloc(1, sizeof *c);
    c->read = read; c->opaque = opaque; return c;
}
long stub_drain(void *p, long limit) {
    struct ctx *x = p; unsigned char buf[2048]; long calls = 0;
    while (!x->ended && calls < limit) { if (x->read(x->opaque, buf, sizeof buf) < 0) x->ended = 1; calls++; }
    return x->ended ? calls : -1;
}
"#;

    /// The movie side of a core linked against it, as PPSSPP's MpegReadbuffer: hands out its bytes, then 0 once empty.
    /// `movie_a`/`movie_b` are two callbacks that both take a null `opaque` and count their own calls.
    const MOVIE: &str = r#"
#include <string.h>
typedef int (*rp_t)(void *, unsigned char *, int);
void *avio_alloc_context(unsigned char *, int, int, void *, rp_t, void *, void *);
long stub_drain(void *, long);
void stub_fail_next(void);
static int movie_read(void *opaque, unsigned char *buf, int size) {
    int *left = opaque; int n = size < *left ? size : *left;
    if (n <= 0) return 0;
    memset(buf, 0, n); *left -= n; return n;
}
long stub_movie_to_end(int bytes, long limit) {
    static int left; left = bytes;
    return stub_drain(avio_alloc_context(0, 0, 0, &left, movie_read, 0, 0), limit);
}
static int left_a, left_b; long calls_a, calls_b;
static int movie_a(void *opaque, unsigned char *buf, int size) { calls_a++; return opaque ? -1 : movie_read(&left_a, buf, size); }
static int movie_b(void *opaque, unsigned char *buf, int size) { calls_b++; return opaque ? -1 : movie_read(&left_b, buf, size); }
/* Two contexts with a null opaque and different callbacks, then both drained: each must read through its own. */
long stub_two_null(long limit, long *drained_a, long *drained_b, long *a, long *b) {
    left_a = 3 * 2048; left_b = 2048; calls_a = calls_b = 0;
    void *ca = avio_alloc_context(0, 0, 0, 0, movie_a, 0, 0);
    void *cb = avio_alloc_context(0, 0, 0, 0, movie_b, 0, 0);
    *drained_a = stub_drain(ca, limit); *drained_b = stub_drain(cb, limit); *a = calls_a; *b = calls_b;
    return ca && cb;
}
/* A context, then a failed allocation with the same (null) opaque and another callback: the first still reads. */
long stub_failed_second(long limit, long *drained_a, long *a, long *b) {
    left_a = 2048; calls_a = calls_b = 0;
    void *ca = avio_alloc_context(0, 0, 0, 0, movie_a, 0, 0);
    stub_fail_next();
    void *cb = avio_alloc_context(0, 0, 0, 0, movie_b, 0, 0);
    *drained_a = stub_drain(ca, limit); *a = calls_a; *b = calls_b;
    return cb == 0;
}
"#;

    #[test]
    fn a_read_of_nothing_ends_the_stream_and_every_other_value_passes() {
        assert_eq!(AVERROR_EOF, -0x20464f45);
        assert_eq!(eof_for_empty(0), AVERROR_EOF);
        assert_eq!(eof_for_empty(2048), 2048);
        assert_eq!(eof_for_empty(-5), -5);
        assert_eq!(eof_for_empty(AVERROR_EOF), AVERROR_EOF);
    }

    /// Builds the stub libavformat and a core linked against it, and loads the core.
    fn movie_core(dir: &TestDir) -> crate::libretro::Core {
        std::fs::write(dir.join("avformat.c"), AVFORMAT).unwrap();
        let cc = |args: &[&std::ffi::OsStr]| {
            let out = std::process::Command::new("cc").args(args).output().expect("the test builds stub libraries and needs a C compiler (cc)");
            assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
        };
        let avformat = dir.join("libavstub.so");
        cc(&["-shared".as_ref(), "-fPIC".as_ref(), "-o".as_ref(), avformat.as_os_str(), dir.join("avformat.c").as_os_str()]);
        std::fs::write(dir.join("movie.c"), MOVIE).unwrap();
        let rpath = format!("-Wl,-rpath,{}", dir.display());
        let libdir = format!("-L{}", dir.display());
        let core = crate::libretro::build_stub_core(dir, "movie_libretro.so", &[dir.join("movie.c").to_str().unwrap(), &libdir, "-lavstub", &rpath]);
        crate::libretro::Core::load(&core, &dir.join("Game.gb"), dir, dir, &[]).expect("the stub core loads")
    }

    /// The whole class, end to end through the real loader: a core (built here with a stub libavformat that follows
    /// FFmpeg 6+) plays a movie to its end. Without [`install`] its last read of 0 bytes spins until the limit, as
    /// WipEout Pure's `Profile_part1.PMF` did on ROCKNIX; with it the stream ends right after the movie's bytes.
    #[test]
    fn movie_end_regression_core_with_system_ffmpeg_reaches_eof_instead_of_spinning() {
        let _l = crate::libretro::core_test_globals();
        let dir = TestDir::new("avio-eof");
        let core = movie_core(&dir);
        let movie: unsafe extern "C" fn(c_int, c_long) -> c_long = unsafe { *core.lib.get(b"stub_movie_to_end").unwrap() };
        // 3 full reads of 2048 bytes and a last one of 1000, then the read that finds the queue empty.
        let calls = unsafe { movie(3 * 2048 + 1000, 10_000) };
        assert_eq!(calls, 5, "the movie's end must end the stream (-1: FFmpeg asked for more until the limit, the 100 % CPU hang)");
        // A second movie in the same game (WipEout plays Profile_part1 and part2) ends as well.
        assert_eq!(unsafe { movie(100, 10_000) }, 2);
        drop(core);
    }

    /// Contexts are told apart by their callback, never by `opaque`: two movies with a null `opaque` and different
    /// callbacks each read through their own, and a failed allocation leaves a live context alone.
    #[test]
    fn contexts_with_the_same_opaque_keep_their_own_callbacks_and_a_failed_allocation_changes_none() {
        let _l = crate::libretro::core_test_globals();
        let dir = TestDir::new("avio-eof-two");
        let before = in_use().1;
        let core = movie_core(&dir);
        type Two = unsafe extern "C" fn(c_long, *mut c_long, *mut c_long, *mut c_long, *mut c_long) -> c_long;
        type Failed = unsafe extern "C" fn(c_long, *mut c_long, *mut c_long, *mut c_long) -> c_long;
        let two: Two = unsafe { *core.lib.get(b"stub_two_null").unwrap() };
        let failed: Failed = unsafe { *core.lib.get(b"stub_failed_second").unwrap() };
        let (mut da, mut a, mut b) = (0, 0, 0);
        assert_eq!(unsafe { failed(10_000, &mut da, &mut a, &mut b) }, 1, "the stub's second allocation fails");
        assert_eq!((da, a, b), (2, 2, 0), "a failed allocation must not turn a live context to its callback");
        assert_eq!(in_use().1, before + 1, "the failed allocation gave back the read function it took");
        let (mut da, mut db, mut a, mut b) = (0, 0, 0, 0);
        assert_eq!(unsafe { two(10_000, &mut da, &mut db, &mut a, &mut b) }, 1);
        // a: 3 full reads + the empty one; b: 1 full read + the empty one. Swapped callbacks would mix the counts.
        assert_eq!((da, db, a, b), (4, 2, 4, 2), "each context must read through its own callback and end at its own movie's end");
        assert_eq!(in_use().1, before + 2, "one read function per distinct callback");
        drop(core);
    }

    /// Unloading the core frees its `alloc_at` and `read_at` functions: nothing points into an unloaded library,
    /// and loading movie cores again and again never runs out of functions.
    #[test]
    fn unloading_the_core_frees_everything_it_took() {
        let _l = crate::libretro::core_test_globals();
        let before = in_use();
        for round in 0..(CORES + 2) {
            let dir = TestDir::new(&format!("avio-eof-unload-{round}"));
            let core = movie_core(&dir);
            let movie: unsafe extern "C" fn(c_int, c_long) -> c_long = unsafe { *core.lib.get(b"stub_movie_to_end").unwrap() };
            assert_eq!(unsafe { movie(100, 10_000) }, 2, "round {round}: the movie ends");
            assert_eq!(in_use(), (before.0 + 1, before.1 + 1), "round {round}: one core function, one read function");
            drop(core);
            assert_eq!(in_use(), before, "round {round}: unloading gives everything back");
        }
    }

    /// An install that rewrites nothing takes nothing: no real `avio_alloc_context` is kept for a core that does not
    /// import it (here the test binary itself, which links no libavformat).
    #[test]
    fn an_install_that_changes_nothing_keeps_nothing() {
        let _l = crate::libretro::core_test_globals();
        let before = in_use();
        let reals: Vec<usize> = REAL.iter().map(|r| r.load(Ordering::Relaxed)).collect();
        let inside = an_install_that_changes_nothing_keeps_nothing as fn() as usize;
        let done = install(inside, Some(eof_for_empty as fn(c_int) -> c_int as usize));
        assert_eq!(done.imports, 0);
        assert_eq!(in_use(), before);
        assert_eq!(REAL.iter().map(|r| r.load(Ordering::Relaxed)).collect::<Vec<_>>(), reals, "no real allocator taken");
        drop(done);
        assert_eq!(install(inside, None).imports, 0);
    }

    /// Two cores patching at once: the second may open a GOT page only after the first closed its own again. Run
    /// through `install` itself with two loaded movie libraries; the first holds its page open a while.
    #[cfg(all(target_os = "linux", target_pointer_width = "64", target_env = "gnu"))]
    #[test]
    fn two_cores_installing_at_once_take_turns_with_their_pages() {
        use std::cell::Cell;
        thread_local!(static WHO: Cell<u8> = const { Cell::new(0) });
        static ORDER: Mutex<Vec<(u8, c_int)>> = Mutex::new(Vec::new());
        unsafe fn recorder(at: *mut c_void, len: usize, prot: c_int) -> c_int {
            let who = WHO.get();
            ORDER.lock().unwrap().push((who, prot));
            // SAFETY: the page `write` asked for.
            let r = unsafe { libc::mprotect(at, len, prot) };
            if who == 1 && prot != libc::PROT_READ {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            r
        }
        let _l = crate::libretro::core_test_globals();
        let dir = TestDir::new("avio-eof-race");
        drop(movie_core(&dir)); // builds libavstub.so and movie.c
        let libs: Vec<libloading::Library> = (1..=2)
            .map(|k| {
                let name = format!("movie{k}_libretro.so");
                let rpath = format!("-Wl,-rpath,{}", dir.display());
                let libdir = format!("-L{}", dir.display());
                // Bound at load (`-z now`): the import's slot lies in the read-only part, as in distribution builds.
                let path = crate::libretro::build_stub_core(&dir, &name, &[dir.join("movie.c").to_str().unwrap(), &libdir, "-lavstub", &rpath, "-Wl,-z,relro,-z,now"]);
                unsafe { libloading::Library::new(&path) }.unwrap()
            })
            .collect();
        let addr = |lib: &libloading::Library, name: &[u8]| unsafe { *lib.get::<unsafe extern "C" fn()>(name).unwrap() as usize };
        let args: Vec<(usize, usize)> = libs.iter().map(|l| (addr(l, b"stub_movie_to_end"), addr(l, b"avio_alloc_context"))).collect();
        ORDER.lock().unwrap().clear();
        let threads: Vec<_> = args
            .into_iter()
            .enumerate()
            .map(|(k, (inside, real))| {
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(30 * k as u64));
                    WHO.set(k as u8 + 1);
                    let done = unsafe { install_with(inside, Some(real), recorder) };
                    let n = done.imports;
                    drop(done);
                    n
                })
            })
            .collect();
        for t in threads {
            assert!(t.join().unwrap() > 0, "both cores' imports rewritten");
        }
        let order = ORDER.lock().unwrap().clone();
        assert!(order.iter().any(|(w, _)| *w == 1) && order.iter().any(|(w, _)| *w == 2), "both opened a read-only page: {order:?}");
        // Every opening is followed by its own closing before anybody else touches a page.
        for pair in order.chunks(2) {
            assert!(matches!(pair, [(a, p), (b, libc::PROT_READ)] if a == b && *p != libc::PROT_READ), "page changes interleaved: {order:?}");
        }
        drop(libs);
    }

    #[cfg(all(target_os = "linux", target_pointer_width = "64", target_env = "gnu"))]
    mod elf {
        use super::super::got::*;
        use std::mem::size_of;

        /// A fake loaded object in one buffer: dynamic section, symbol table, string table, relocations and a GOT slot,
        /// every pointer given as an offset from the base as in an unrelocated dynamic section.
        struct Fake {
            mem: Vec<u64>,
        }
        const DYN: usize = 0;
        const SYMTAB: usize = 512;
        const STRTAB: usize = 1024;
        const RELA: usize = 1536;
        const GOT: usize = 2048;
        const SIZE: usize = 4096;
        const NAME: &[u8] = b"avio_alloc_context";

        impl Fake {
            fn new() -> Fake {
                let mut f = Fake { mem: vec![0; SIZE / 8] };
                let strings = b"\0avio_alloc_context\0";
                f.dynamic(&[
                    (DT_STRTAB, STRTAB as u64),
                    (DT_STRSZ, strings.len() as u64),
                    (DT_SYMTAB, SYMTAB as u64),
                    (DT_SYMENT, size_of::<Sym>() as u64),
                    (DT_RELA, RELA as u64),
                    (DT_RELASZ, size_of::<Rela>() as u64),
                    (DT_RELAENT, size_of::<Rela>() as u64),
                    (DT_NULL, 0),
                ]);
                f.bytes(STRTAB)[..strings.len()].copy_from_slice(strings);
                f.sym(1, Sym { name: 1, info: 0x12, other: 0, shndx: 0, value: 0, size: 0 });
                f.rela(0, Rela { offset: GOT as u64, info: (1 << 32) | SLOTS[0] as u64, addend: 0 });
                f
            }
            fn base(&self) -> u64 {
                self.mem.as_ptr() as u64
            }
            fn bytes(&mut self, at: usize) -> &mut [u8] {
                // SAFETY: inside the buffer.
                unsafe { std::slice::from_raw_parts_mut((self.mem.as_mut_ptr() as *mut u8).add(at), SIZE - at) }
            }
            fn dynamic(&mut self, entries: &[(i64, u64)]) {
                for (k, (tag, val)) in entries.iter().enumerate() {
                    self.mem[DYN / 8 + 2 * k] = *tag as u64;
                    self.mem[DYN / 8 + 2 * k + 1] = *val;
                }
            }
            fn set(&mut self, tag: i64, val: u64) {
                let k = (0..32).find(|k| self.mem[DYN / 8 + 2 * k] as i64 == tag).unwrap();
                self.mem[DYN / 8 + 2 * k + 1] = val;
            }
            fn sym(&mut self, i: usize, s: Sym) {
                // SAFETY: inside the buffer, aligned.
                unsafe { (self.mem.as_mut_ptr().add(SYMTAB / 8) as *mut Sym).add(i).write(s) }
            }
            fn rela(&mut self, i: usize, r: Rela) {
                // SAFETY: inside the buffer, aligned.
                unsafe { (self.mem.as_mut_ptr().add(RELA / 8) as *mut Rela).add(i).write(r) }
            }
            fn image(&self, dynsz: u64, writable: bool) -> Image {
                let base = self.base();
                Image { base, loads: vec![Load { start: base, end: base + SIZE as u64, writable }], dynamic: Some((base + DYN as u64, dynsz)), relro: (0, 0) }
            }
            fn slots(&self) -> Vec<usize> {
                self.slots_in(&self.image(SYMTAB as u64, true))
            }
            fn slots_in(&self, image: &Image) -> Vec<usize> {
                // SAFETY: the image is our buffer; `imports` must stay inside it.
                unsafe { imports(image, NAME, 4096) }.into_iter().map(|s| s.addr).collect()
            }
        }

        #[test]
        fn a_consistent_object_gives_its_import() {
            let f = Fake::new();
            assert_eq!(f.slots(), vec![(f.base() + GOT as u64) as usize]);
        }

        /// Every broken or truncated table is refused as a whole, before anything outside the object is read or a
        /// slot is written; none of these may crash.
        #[test]
        fn broken_or_truncated_dynamic_tables_give_no_slot_and_read_nothing_outside() {
            let far = 1u64 << 40;
            let cases: Vec<(&str, Box<dyn Fn(&mut Fake) -> Option<Image>>)> = vec![
                ("no dynamic section", Box::new(|f: &mut Fake| Some(Image { dynamic: None, ..f.image(0, true) }))),
                ("DT_NULL past the dynamic segment's size", Box::new(|f: &mut Fake| Some(f.image(3 * 16, true)))),
                ("dynamic section outside every segment", Box::new(|f: &mut Fake| Some(Image { dynamic: Some((f.base() + far, 512)), ..f.image(0, true) }))),
                ("string table outside", Box::new(|f: &mut Fake| { f.set(DT_STRTAB, far); None })),
                ("string table runs past the segment", Box::new(|f: &mut Fake| { f.set(DT_STRSZ, far); None })),
                ("name not terminated inside DT_STRSZ", Box::new(|f: &mut Fake| { f.set(DT_STRSZ, 8); None })),
                ("no DT_STRSZ", Box::new(|f: &mut Fake| { f.set(DT_STRSZ, 0); None })),
                ("name offset past the table", Box::new(|f: &mut Fake| { f.sym(1, Sym { name: 4000, info: 0x12, other: 0, shndx: 0, value: 0, size: 0 }); None })),
                ("symbol index far past the table", Box::new(|f: &mut Fake| { f.rela(0, Rela { offset: GOT as u64, info: (1_000_000 << 32) | SLOTS[0] as u64, addend: 0 }); None })),
                ("symbol index running into the string table", Box::new(|f: &mut Fake| { f.rela(0, Rela { offset: GOT as u64, info: (25 << 32) | SLOTS[0] as u64, addend: 0 }); None })),
                ("symbol table outside", Box::new(|f: &mut Fake| { f.set(DT_SYMTAB, far); None })),
                ("relocations run past the segment", Box::new(|f: &mut Fake| { f.set(DT_RELASZ, far * 24); None })),
                ("relocation size not whole entries", Box::new(|f: &mut Fake| { f.set(DT_RELASZ, 25); None })),
                ("misaligned relocations", Box::new(|f: &mut Fake| { f.set(DT_RELA, RELA as u64 + 1); None })),
                ("wrong relocation entry size", Box::new(|f: &mut Fake| { f.set(DT_RELAENT, 16); None })),
                ("wrong symbol entry size", Box::new(|f: &mut Fake| { f.set(DT_SYMENT, 16); None })),
                ("GOT slot outside the object", Box::new(|f: &mut Fake| { f.rela(0, Rela { offset: far, info: (1 << 32) | SLOTS[0] as u64, addend: 0 }); None })),
                ("GOT slot misaligned", Box::new(|f: &mut Fake| { f.rela(0, Rela { offset: GOT as u64 + 3, info: (1 << 32) | SLOTS[0] as u64, addend: 0 }); None })),
                ("GOT slot past the end", Box::new(|f: &mut Fake| { f.rela(0, Rela { offset: SIZE as u64, info: (1 << 32) | SLOTS[0] as u64, addend: 0 }); None })),
                ("GOT slot in a read-only segment", Box::new(|f: &mut Fake| Some(f.image(SYMTAB as u64, false)))),
            ];
            for (what, broken) in cases {
                let mut f = Fake::new();
                let image = broken(&mut f).unwrap_or_else(|| f.image(SYMTAB as u64, true));
                assert_eq!(f.slots_in(&image), Vec::<usize>::new(), "{what}: must give no slot");
            }
        }

        /// A symbol the object defines itself (FFmpeg built in) and another name are left alone.
        #[test]
        fn defined_or_other_symbols_are_left_alone() {
            let mut f = Fake::new();
            f.sym(1, Sym { name: 1, info: 0x12, other: 0, shndx: 12, value: 64, size: 8 });
            assert!(f.slots().is_empty());
            let mut f = Fake::new();
            f.sym(1, Sym { name: 5, info: 0x12, other: 0, shndx: 0, value: 0, size: 0 });
            assert!(f.slots().is_empty());
        }

        use std::ffi::{c_int, c_void};

        unsafe fn fails_to_close(_: *mut c_void, _: usize, prot: c_int) -> c_int {
            if prot == libc::PROT_READ { -1 } else { 0 }
        }

        /// A page that can't be made read-only again is a failure, and the slot keeps what it held.
        #[test]
        fn a_page_that_stays_writable_is_a_failure_and_the_slot_is_left_as_it_was() {
            let mut cell: usize = 0x1234;
            let slot = Slot { addr: &mut cell as *mut usize as usize, relro: true };
            let ok = unsafe { write(&lock(), &slot, 0x5678, fails_to_close) };
            assert!(!ok, "a failed mprotect back to read-only must not count as written");
            assert_eq!(cell, 0x1234);
        }
    }
}
