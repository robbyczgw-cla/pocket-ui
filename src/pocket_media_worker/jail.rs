//! What the worker does before it reads the first byte of a file: check what it was given, load the engine, and give up
//! everything it won't need for decoding.
//!
//! The order matters. Rights go first, then the engine is proven and loaded, then the C library does the things it would
//! otherwise do later (and be killed for), and the system call filter comes last. The app looks at the result from
//! outside ([`confirm`]) before it hands over any work.
//!
//! One kernel Pocket Media runs on, the TrimUI's, is built without seccomp. There, and only there, a worker is taken without
//! the filter. Every other layer still has to be seen: a user of its own without capabilities or groups, an empty root, the
//! limits (no new descriptor, so no file and no socket), and only the channel and the read-only media file open.

use super::ffi::{self, GetApi};
use super::ipc::Pictures;
use super::worker::Role;
use super::{seal, EngineProofRef};
use std::ffi::{c_int, c_void};
use std::io;
use std::mem::{offset_of, zeroed};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;

pub const FD_CHANNEL: c_int = 3;
pub const FD_MEDIA: c_int = 4;
pub const FD_PICTURES: c_int = 5;
pub const FD_ENGINE: c_int = 6;
pub const FD_PROOF: c_int = 7;

/// Which jail both sides agree on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Mode {
    /// Every layer. The only one the app uses.
    Full,
    /// For tests that don't run as root: no user of its own, no empty root, no limit for threads.
    UnprivilegedForTest,
}

/// The step of the start that failed. The number is the worker's message and part of its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Step {
    /// Not started the way [`super::MediaWorker`] does it.
    Arguments = 1,
    Privileges,
    /// The app was gone before the worker could tie its life to it.
    Parent,
    Environment,
    Malloc,
    Descriptors,
    Pictures,
    /// The signed manifest is missing, unsealed, not signed by us or about another interface or system.
    Proof,
    /// The engine isn't the one the manifest names, or can still be changed.
    Engine,
    Load,
    Warm,
    Root,
    Limits,
    /// Something that has to be impossible by now still worked.
    SelfTest,
    Filter,
    Interface,
}

const STEPS: [Step; 16] = [
    Step::Arguments, Step::Privileges, Step::Parent, Step::Environment, Step::Malloc, Step::Descriptors, Step::Pictures,
    Step::Proof, Step::Engine, Step::Load, Step::Warm, Step::Root, Step::Limits, Step::SelfTest, Step::Filter, Step::Interface,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failure {
    pub step: Step,
    pub errno: i32,
}

impl Failure {
    pub(super) fn from_numbers(step: u32, errno: u32) -> Option<Failure> {
        STEPS.into_iter().find(|&s| s as u32 == step).map(|step| Failure { step, errno: errno as i32 })
    }
}

/// The failure of `step` with the C library's last error.
fn last(step: Step) -> Failure {
    Failure { step, errno: io::Error::last_os_error().raw_os_error().unwrap_or(0) }
}

fn plain(step: Step) -> Failure {
    Failure { step, errno: 0 }
}

fn check(step: Step, ok: bool) -> Result<(), Failure> {
    if ok { Ok(()) } else { Err(last(step)) }
}

/// A worker that can do nothing but decode.
pub(super) struct Jailed {
    /// Not called yet: engine code only ever runs in the closed jail.
    pub get: GetApi,
    pub pictures: Pictures,
    pub media_len: i64,
}

/// All steps in their order. Afterwards only descriptors 0 to 4 are open, and any system call off the list ends the process.
///
/// # Safety
/// Only in a worker process, on its only thread: this changes the whole process for good.
pub(super) unsafe fn lock_down(
    role: Role,
    mode: Mode,
    parent: i32,
    verify: impl FnOnce(&[u8], &[u8]) -> Option<EngineProofRef>,
) -> Result<Jailed, Failure> {
    // SAFETY: system calls on this process's own state and on descriptors nobody else in it uses.
    unsafe {
        close_from(FD_PROOF + 1);
        libc::prctl(libc::PR_SET_NAME, c"pocket-mworker".as_ptr());
        // When memory runs out, a film ends before the app does.
        let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
        let root = match mode {
            Mode::Full => {
                let root = empty_root()?;
                drop_privileges(role)?;
                Some(root)
            }
            Mode::UnprivilegedForTest => None,
        };
        check(Step::Privileges, libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0)?;
        // After the change of user, which takes the signal off again.
        check(Step::Privileges, libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0)?;
        if libc::getppid() != parent {
            return Err(plain(Step::Parent));
        }
        if !environment_ok() {
            return Err(plain(Step::Environment));
        }
        // With a second arena, freeing memory can open /proc/sys/vm/overcommit_memory. Has to come before the engine.
        check(Step::Malloc, libc::mallopt(libc::M_ARENA_MAX, 1) == 1)?;
        let media_len = check_descriptors()?;
        let pictures = Pictures::for_worker(BorrowedFd::borrow_raw(FD_PICTURES), role.slots())
            .map_err(|e| Failure { step: Step::Pictures, errno: e.raw_os_error().unwrap_or(0) })?;
        libc::close(FD_PICTURES);
        prove_engine(verify)?;
        let get = load_engine()?;
        libc::close(FD_ENGINE);
        warm_libc()?;
        if let Some(root) = root {
            enter_root(root)?;
        }
        limits(role, mode)?;
        self_test(mode)?;
        filter()?;
        Ok(Jailed { get, pictures, media_len })
    }
}

unsafe fn close_from(first: c_int) {
    // SAFETY: closes descriptors of this process that nothing uses.
    unsafe {
        if libc::syscall(libc::SYS_close_range, first as libc::c_uint, libc::c_uint::MAX, 0) == 0 {
            return;
        }
        // Kernels before 5.9.
        let mut limit: libc::rlimit = zeroed();
        libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit);
        for fd in first..limit.rlim_cur.min(1 << 20) as c_int {
            libc::close(fd);
        }
    }
}

/// A folder that is already deleted: nothing is in it, and the kernel lets nobody put anything there.
unsafe fn empty_root() -> Result<OwnedFd, Failure> {
    let mut path = *b"/tmp/pocket-media-XXXXXX\0";
    // SAFETY: `path` is a writable C string; the descriptor gets one owner.
    unsafe {
        check(Step::Root, !libc::mkdtemp(path.as_mut_ptr().cast()).is_null())?;
        let fd = libc::open(path.as_ptr().cast(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let opened = if fd < 0 { Err(last(Step::Root)) } else { Ok(OwnedFd::from_raw_fd(fd)) };
        // The worker's own user has to be able to step into it.
        let open_to_all = fd >= 0 && libc::fchmod(fd, 0o555) == 0;
        let removed = libc::rmdir(path.as_ptr().cast()) == 0;
        check(Step::Root, open_to_all && removed)?;
        opened
    }
}

unsafe fn enter_root(root: OwnedFd) -> Result<(), Failure> {
    // SAFETY: plain system calls. chroot was the last thing any capability was kept for.
    unsafe {
        check(Step::Root, libc::fchdir(root.as_raw_fd()) == 0 && libc::chroot(c".".as_ptr()) == 0 && libc::chdir(c"/".as_ptr()) == 0)?;
        set_capabilities(0)
    }
}

/// Another user without groups and rights, one per role. Only root can do that, so without it there is no worker.
unsafe fn drop_privileges(role: Role) -> Result<(), Failure> {
    const CAP_SYS_CHROOT: u32 = 18;
    // SAFETY: plain system calls.
    unsafe {
        if libc::geteuid() != 0 {
            return Err(Failure { step: Step::Privileges, errno: libc::EPERM });
        }
        for cap in 0..64 {
            let dropped = libc::prctl(libc::PR_CAPBSET_DROP, cap, 0, 0, 0) == 0;
            check(Step::Privileges, dropped || io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL))?;
        }
        let id = role.user_id();
        let done = libc::prctl(libc::PR_SET_KEEPCAPS, 1, 0, 0, 0) == 0
            && libc::setgroups(0, std::ptr::null()) == 0
            && libc::setresgid(id, id, id) == 0
            && libc::setresuid(id, id, id) == 0;
        check(Step::Privileges, done)?;
        set_capabilities(1 << CAP_SYS_CHROOT)?;
        let sealed = libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0) == 0 && libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) == 0;
        check(Step::Privileges, sealed)
    }
}

/// `keep` is permitted and in effect, everything else is gone.
unsafe fn set_capabilities(keep: u32) -> Result<(), Failure> {
    #[repr(C)]
    struct Head {
        version: u32,
        pid: c_int,
    }
    let head = Head { version: 0x2008_0522, pid: 0 };
    // Effective, permitted, inheritable; the lower 32 capabilities, then the upper.
    let sets = [[keep, keep, 0u32], [0; 3]];
    // SAFETY: both structures are laid out as version 3 of the call wants them.
    check(Step::Privileges, unsafe { libc::syscall(libc::SYS_capset, &head, &sets) } == 0)
}

/// Nothing but the loader's search path: no `LD_PRELOAD`, `LD_AUDIT`, `GCONV_PATH` or `GLIBC_TUNABLES` has a say here.
fn environment_ok() -> bool {
    std::env::vars_os().all(|(name, _)| name == "LD_LIBRARY_PATH")
}

/// The channel is a message socket, the media file a plain file open for reading only. Returns the file's length.
unsafe fn check_descriptors() -> Result<i64, Failure> {
    // SAFETY: the structures outlive the calls that fill them.
    unsafe {
        let mut kind: c_int = 0;
        let mut len = size_of::<c_int>() as libc::socklen_t;
        let asked = libc::getsockopt(FD_CHANNEL, libc::SOL_SOCKET, libc::SO_TYPE, (&raw mut kind).cast(), &mut len);
        check(Step::Descriptors, asked == 0)?;
        let mut st: libc::stat = zeroed();
        let flags = libc::fcntl(FD_MEDIA, libc::F_GETFL);
        check(Step::Descriptors, flags >= 0 && libc::fstat(FD_MEDIA, &mut st) == 0)?;
        let file_ok = st.st_mode & libc::S_IFMT == libc::S_IFREG && flags & libc::O_ACCMODE == libc::O_RDONLY;
        if kind != libc::SOCK_SEQPACKET || !file_ok {
            return Err(plain(Step::Descriptors));
        }
        Ok(i64::from(st.st_size))
    }
}

/// The signature first, then the engine against what was signed. The worker doesn't take the app's word for either.
unsafe fn prove_engine(verify: impl FnOnce(&[u8], &[u8]) -> Option<EngineProofRef>) -> Result<(), Failure> {
    // SAFETY: both descriptors were given to this process for exactly this, and are closed only by the caller or below.
    let (engine, proof) = unsafe { (BorrowedFd::borrow_raw(FD_ENGINE), BorrowedFd::borrow_raw(FD_PROOF)) };
    let (manifest, sig) = seal::read_proof(proof).map_err(|_| plain(Step::Proof))?;
    let named = verify(&manifest, &sig).ok_or(plain(Step::Proof))?;
    if named.abi != ffi::PM_ABI || named.target != ffi::TARGET {
        return Err(plain(Step::Proof));
    }
    seal::verify_sealed_fd(engine, named.size, &named.sha256).map_err(|_| plain(Step::Engine))?;
    // SAFETY: not used after this.
    unsafe { libc::close(FD_PROOF) };
    Ok(())
}

unsafe fn load_engine() -> Result<GetApi, Failure> {
    // SAFETY: the engine's bytes are the signed ones. It is never unloaded, so its symbol stays valid.
    unsafe {
        // The C library's own parts the engine may ask for. Loaded first, so that the engine alone counts below; one that is
        // missing here but needed there fails the engine's own load.
        for lib in [c"libm.so.6", c"libpthread.so.0", c"libdl.so.2"] {
            libc::dlopen(lib.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        }
        let before = loaded_objects();
        let engine = libc::dlopen(c"/proc/self/fd/6".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if engine.is_null() || loaded_objects() != before + 1 {
            return Err(plain(Step::Load));
        }
        let get = libc::dlsym(engine, c"pocket_media_api".as_ptr());
        if get.is_null() {
            return Err(plain(Step::Load));
        }
        Ok(std::mem::transmute::<*mut c_void, GetApi>(get))
    }
}

fn loaded_objects() -> usize {
    unsafe extern "C" fn count(_: *mut libc::dl_phdr_info, _: usize, n: *mut c_void) -> c_int {
        // SAFETY: `n` is the counter below.
        unsafe { *n.cast::<usize>() += 1 };
        0
    }
    let mut n = 0usize;
    // SAFETY: the callback only touches `n`, which outlives the call.
    unsafe { libc::dl_iterate_phdr(Some(count), (&raw mut n).cast()) };
    n
}

/// Two things glibc puts off until they are needed, when the filter would end the process for them: reading the time
/// zone's file (FFmpeg formats a film's creation time), and the signal handlers it installs with the first thread.
unsafe fn warm_libc() -> Result<(), Failure> {
    extern "C" {
        fn tzset();
    }
    extern "C" fn nothing(arg: *mut c_void) -> *mut c_void {
        arg
    }
    // SAFETY: this is the process's only thread, so nobody reads the environment meanwhile; the new one is joined at once.
    unsafe {
        check(Step::Warm, libc::setenv(c"TZ".as_ptr(), b"UTC0\0".as_ptr().cast(), 1) == 0)?;
        tzset();
        let mut thread: libc::pthread_t = zeroed();
        let errno = libc::pthread_create(&mut thread, std::ptr::null(), nothing, std::ptr::null_mut());
        if errno != 0 {
            return Err(Failure { step: Step::Warm, errno });
        }
        let errno = libc::pthread_join(thread, std::ptr::null_mut());
        if errno != 0 {
            return Err(Failure { step: Step::Warm, errno });
        }
    }
    Ok(())
}

/// The threads a worker's user may have at once. Without the call filter nothing else keeps a worker from starting
/// processes, so it gets little room: the engine's four decoder threads, its own, and some spare.
fn most_threads(role: Role, filtered: bool) -> u64 {
    if filtered { role.threads() } else { role.threads().min(8) }
}

/// Soft and hard, so that nothing takes them back. Fixed numbers, so that the app can check each one from outside.
unsafe fn limits(role: Role, mode: Mode) -> Result<(), Failure> {
    let set = |what, most: u64| {
        // Every limit set here fits the 32 bits `rlim_t` has on 32-bit ARM.
        let limit = libc::rlimit { rlim_cur: most as libc::rlim_t, rlim_max: most as libc::rlim_t };
        // SAFETY: a valid structure and a resource the kernel knows.
        check(Step::Limits, unsafe { libc::setrlimit(what, &limit) } == 0)
    };
    set(libc::RLIMIT_AS, role.memory())?;
    set(libc::RLIMIT_FSIZE, 0)?;
    set(libc::RLIMIT_CORE, 0)?;
    if let Some(seconds) = role.cpu_seconds() {
        set(libc::RLIMIT_CPU, seconds)?;
    }
    // Counts every thread of the user. That says something only about a user of the worker's own.
    if mode == Mode::Full {
        set(libc::RLIMIT_NPROC, most_threads(role, kernel_has_seccomp()))?;
    }
    set(libc::RLIMIT_NOFILE, 0)
}

/// Before the filter, because that would answer each attempt with the end of the process.
unsafe fn self_test(mode: Mode) -> Result<(), Failure> {
    // SAFETY: system calls that have to fail.
    let escaped = unsafe {
        libc::open(c"/".as_ptr(), libc::O_RDONLY) >= 0
            || libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) >= 0
            || (mode == Mode::Full && libc::setresuid(0, 0, 0) == 0)
    };
    if escaped { Err(plain(Step::SelfTest)) } else { Ok(()) }
}

/// The filter as a list of the kernel's little instructions. Each rule leaves the call's number loaded or ends.
struct Rules(Vec<libc::sock_filter>);

impl Rules {
    fn op(&mut self, code: u32, k: u32, jt: u8, jf: u8) {
        self.0.push(libc::sock_filter { code: code as u16, jt, jf, k });
    }

    fn load(&mut self, offset: usize) {
        self.op(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, offset as u32, 0, 0);
    }

    /// The lower half of argument `n`: all the flags and descriptors looked at here fit in it.
    fn load_arg(&mut self, n: usize) {
        self.load(offset_of!(libc::seccomp_data, args) + 8 * n);
    }

    fn equals(&mut self, k: u32, yes: u8, no: u8) {
        self.op(libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K, k, yes, no);
    }

    fn has_bit(&mut self, k: u32, yes: u8, no: u8) {
        self.op(libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K, k, yes, no);
    }

    fn answer(&mut self, with: u32) {
        self.op(libc::BPF_RET | libc::BPF_K, with, 0, 0);
    }

    fn allow(&mut self) {
        self.answer(libc::SECCOMP_RET_ALLOW);
    }

    /// Ends the whole process, not just the thread: nothing here handles the signal.
    fn deny(&mut self) {
        self.answer(libc::SECCOMP_RET_TRAP);
    }

    fn call(&mut self, nr: libc::c_long) {
        self.equals(nr as u32, 0, 1);
        self.allow();
    }

    /// `nr` only if its first argument is `value`.
    fn call_with(&mut self, nr: libc::c_long, value: c_int) {
        self.equals(nr as u32, 0, 4);
        self.load_arg(0);
        self.equals(value as u32, 0, 1);
        self.allow();
        self.deny();
    }
}

fn rules() -> Vec<libc::sock_filter> {
    const ARCH: u32 = if cfg!(target_arch = "aarch64") { 0xC000_00B7 } else { 0xC000_003E };
    // 32-bit ARM maps memory through mmap2. The engine has no 32-bit build and `ARCH` names no such machine, so the
    // first rule refuses every call there.
    #[cfg(target_arch = "arm")]
    const MMAP: libc::c_long = libc::SYS_mmap2;
    #[cfg(not(target_arch = "arm"))]
    const MMAP: libc::c_long = libc::SYS_mmap;
    const EXEC: u32 = libc::PROT_EXEC as u32;
    const THREAD: u32 = (libc::CLONE_THREAD | libc::CLONE_VM) as u32;
    let mut r = Rules(Vec::with_capacity(96));
    r.load(offset_of!(libc::seccomp_data, arch));
    r.equals(ARCH, 1, 0);
    r.deny();
    r.load(offset_of!(libc::seccomp_data, nr));
    r.call_with(libc::SYS_read, FD_CHANNEL);
    r.call_with(libc::SYS_write, FD_CHANNEL);
    r.call_with(libc::SYS_pread64, FD_MEDIA);
    r.call_with(libc::SYS_lseek, FD_MEDIA);
    r.call_with(libc::SYS_fstat, FD_MEDIA);
    // Memory that belongs to no file and never runs.
    r.equals(MMAP as u32, 0, 6);
    r.load_arg(2);
    r.has_bit(EXEC, 2, 0);
    r.load_arg(3);
    r.has_bit(libc::MAP_ANONYMOUS as u32, 1, 0);
    r.deny();
    r.allow();
    r.equals(libc::SYS_mprotect as u32, 0, 4);
    r.load_arg(2);
    r.has_bit(EXEC, 0, 1);
    r.deny();
    r.allow();
    // Threads, no processes. clone3 hides its flags behind a pointer; told that it doesn't exist, glibc takes clone.
    r.equals(libc::SYS_clone as u32, 0, 5);
    r.load_arg(0);
    r.op(libc::BPF_ALU | libc::BPF_AND | libc::BPF_K, THREAD, 0, 0);
    r.equals(THREAD, 0, 1);
    r.allow();
    r.deny();
    r.equals(libc::SYS_clone3 as u32, 0, 1);
    r.answer(libc::SECCOMP_RET_ERRNO | libc::ENOSYS as u32);
    r.call_with(libc::SYS_prctl, libc::PR_SET_NAME);
    for nr in [
        libc::SYS_munmap, libc::SYS_mremap, libc::SYS_madvise, libc::SYS_brk, libc::SYS_futex, libc::SYS_sched_yield,
        libc::SYS_sched_getaffinity, libc::SYS_clock_gettime, libc::SYS_clock_nanosleep, libc::SYS_nanosleep,
        libc::SYS_rt_sigprocmask, libc::SYS_rt_sigreturn, libc::SYS_restart_syscall, libc::SYS_gettid,
        libc::SYS_set_robust_list, libc::SYS_rseq, libc::SYS_exit, libc::SYS_exit_group,
    ] {
        r.call(nr);
    }
    r.deny();
    r.0
}

/// The TrimUI's stock kernel is built without seccomp; asked for the mode, such a kernel says there is no such thing.
fn kernel_has_seccomp() -> bool {
    // SAFETY: asks about this thread and changes nothing.
    let mode = unsafe { libc::prctl(libc::PR_GET_SECCOMP) };
    mode >= 0 || io::Error::last_os_error().raw_os_error() != Some(libc::EINVAL)
}

unsafe fn filter() -> Result<(), Failure> {
    // Nothing to install then. Whether such a worker gets work is the app's call ([`confirm`]).
    if !kernel_has_seccomp() {
        return Ok(());
    }
    let mut rules = rules();
    let program = libc::sock_fprog { len: rules.len() as u16, filter: rules.as_mut_ptr() };
    // SAFETY: `program` and the rules outlive the call, and the kernel keeps its own copy.
    check(Step::Filter, unsafe { libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) } == 0)
}

/// A part of the jail that is missing when seen from outside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// The process can't be looked at, so nothing is certain.
    NoLook,
    Filter,
    NewPrivileges,
    User,
    Capabilities,
    Root,
    Limits,
    Descriptors,
    ReadOnlyMedia,
}

/// What the kernel tells the app about a worker.
#[derive(Clone)]
struct Seen {
    status: String,
    limits: String,
    /// The worker's root belongs to root and has nothing in it.
    empty_root: bool,
    open: Vec<String>,
    /// `fdinfo` of the media file.
    media: String,
    /// Kernels before 4.10 enforce `NO_NEW_PRIVS`, but have no line for it.
    shows_new_privileges: bool,
    /// A worker without the call filter is taken: only on a TrimUI whose kernel has none.
    unfiltered: bool,
}

impl Seen {
    /// All of it or nothing: what can't be read counts as missing.
    fn look(pid: i32) -> Option<Seen> {
        let read = |what: &str| std::fs::read_to_string(format!("/proc/{pid}/{what}")).ok();
        let root = format!("/proc/{pid}/root/");
        let owner = std::fs::metadata(&root).ok()?.uid();
        let empty = std::fs::read_dir(&root).ok()?.next().is_none();
        let mut open = Vec::new();
        for entry in std::fs::read_dir(format!("/proc/{pid}/fd")).ok()? {
            open.push(entry.ok()?.file_name().into_string().ok()?);
        }
        open.sort();
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
        Some(Seen {
            status: read("status")?,
            limits: read("limits")?,
            empty_root: owner == 0 && empty,
            open,
            media: read("fdinfo/4")?,
            shows_new_privileges: kernel_version(&release)? >= (4, 10),
            unfiltered: !kernel_has_seccomp() && crate::addons::loader::this_system() == "brick",
        })
    }

    fn field(&self, name: &[u8]) -> Option<&str> {
        after(&self.status, name)?.strip_prefix(':').map(str::trim)
    }

    /// Soft and hard limit are both exactly `most`.
    fn limited(&self, name: &[u8], most: u64) -> bool {
        let most = most.to_string();
        after(&self.limits, name).is_some_and(|v| v.split_whitespace().take(2).eq([&most, &most]))
    }

    fn judge(&self, role: Role, mode: Mode) -> Result<(), Layer> {
        let demand = |ok: bool, what| if ok { Ok(()) } else { Err(what) };
        let filtered = self.field(b"Seccomp");
        demand(filtered == Some("2") || (self.unfiltered && filtered.is_none()), Layer::Filter)?;
        let no_new = match self.field(b"NoNewPrivs") {
            Some(v) => v == "1",
            // There the filter proves it: the kernel takes none from a process without rights that hasn't set this. Without
            // a filter the worker's own step is all the proof there is.
            None => !self.shows_new_privileges,
        };
        demand(no_new, Layer::NewPrivileges)?;
        let limits = [
            (b"Max address space".as_slice(), Some(role.memory())),
            (b"Max file size", Some(0)),
            (b"Max core file size", Some(0)),
            (b"Max open files", Some(0)),
            (b"Max cpu time", role.cpu_seconds()),
            (b"Max processes", (mode == Mode::Full).then(|| most_threads(role, filtered.is_some()))),
        ];
        demand(limits.into_iter().all(|(name, most)| most.is_none_or(|most| self.limited(name, most))), Layer::Limits)?;
        if mode == Mode::Full {
            let id = role.user_id().to_string();
            let all = |name: &[u8]| self.field(name).is_some_and(|v| v.split_whitespace().eq([&id; 4]));
            demand(all(b"Uid") && all(b"Gid") && self.field(b"Groups") == Some(""), Layer::User)?;
            let none = |name: &[u8]| self.field(name).is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b == b'0'));
            demand([b"CapInh", b"CapPrm", b"CapEff", b"CapBnd", b"CapAmb"].into_iter().all(|name| none(name)), Layer::Capabilities)?;
            demand(self.empty_root, Layer::Root)?;
        }
        demand(self.open == ["0", "1", "2", "3", "4"], Layer::Descriptors)?;
        let flags = self.media.lines().find_map(|l| l.strip_prefix("flags:")).and_then(|v| i32::from_str_radix(v.trim(), 8).ok());
        demand(flags.is_some_and(|f| f & libc::O_ACCMODE == libc::O_RDONLY), Layer::ReadOnlyMedia)
    }
}

/// The rest of the line that begins with `name` as a whole.
fn after<'a>(text: &'a str, name: &[u8]) -> Option<&'a str> {
    let named = |l: &&str| l.as_bytes().strip_prefix(name).is_some_and(|rest| matches!(rest.first(), Some(b':' | b' ')));
    text.lines().find(named).map(|l| &l[name.len()..])
}

/// "4.9.170-something" as (4, 9).
fn kernel_version(release: &str) -> Option<(u32, u32)> {
    let mut numbers = release.trim().split(|c: char| !c.is_ascii_digit()).map(str::parse);
    Some((numbers.next()?.ok()?, numbers.next()?.ok()?))
}

/// The jail as the kernel sees it, read by the app before the worker gets any work. `Err` names the first part that is
/// missing or can't be seen.
pub(super) fn confirm(pid: i32, role: Role, mode: Mode) -> Result<(), Layer> {
    let seen = Seen::look(pid).ok_or(Layer::NoLook)?;
    seen.judge(role, mode)?;
    if seen.unfiltered {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| eprintln!("pocket media: this kernel has no seccomp, workers run without their call filter"));
    }
    Ok(())
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{:?}, errno {}", self.step, self.errno)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROLES: [Role; 4] = [Role::Play, Role::Preload, Role::Probe, Role::SelfTest];

    /// A complete jail, in the words of the kernel.
    fn complete(role: Role) -> Seen {
        let id = role.user_id();
        let none = "0000000000000000";
        let line = |name: &str, most: String, unit: &str| format!("{name:<26}{most:<21}{most:<21}{unit}\n");
        let cpu = role.cpu_seconds().map_or("unlimited".to_string(), |s| s.to_string());
        Seen {
            status: format!(
                "Name:\tpocket-mworker\nUid:\t{id}\t{id}\t{id}\t{id}\nGid:\t{id}\t{id}\t{id}\t{id}\nGroups:\t \n\
                 CapInh:\t{none}\nCapPrm:\t{none}\nCapEff:\t{none}\nCapBnd:\t{none}\nCapAmb:\t{none}\n\
                 NoNewPrivs:\t1\nSeccomp:\t2\nSeccomp_filters:\t1\n"
            ),
            limits: [
                "Limit                     Soft Limit           Hard Limit           Units\n".to_string(),
                line("Max cpu time", cpu, "seconds"),
                line("Max file size", "0".into(), "bytes"),
                line("Max core file size", "0".into(), "bytes"),
                line("Max processes", role.threads().to_string(), "processes"),
                line("Max open files", "0".into(), "files"),
                line("Max address space", role.memory().to_string(), "bytes"),
            ].concat(),
            empty_root: true,
            open: ["0", "1", "2", "3", "4"].map(String::from).to_vec(),
            media: "pos:\t0\nflags:\t0100000\nmnt_id:\t29\n".into(),
            shows_new_privileges: true,
            unfiltered: false,
        }
    }

    #[test]
    fn a_complete_jail_is_confirmed_for_every_role() {
        for role in ROLES {
            assert_eq!(complete(role).judge(role, Mode::Full), Ok(()), "{role:?}");
        }
    }

    /// Each line of the kernel's answer is needed: without it, or with another value, the worker isn't used.
    #[test]
    fn no_part_of_the_jail_can_be_missing_or_different() {
        let names = [
            ("Seccomp", Layer::Filter), ("NoNewPrivs", Layer::NewPrivileges), ("Uid", Layer::User), ("Gid", Layer::User),
            ("Groups", Layer::User), ("CapInh", Layer::Capabilities), ("CapPrm", Layer::Capabilities),
            ("CapEff", Layer::Capabilities), ("CapBnd", Layer::Capabilities), ("CapAmb", Layer::Capabilities),
        ];
        let limits = ["Max file size", "Max core file size", "Max processes", "Max open files", "Max address space", "Max cpu time"];
        let change = |text: &str, name: &str, to: Option<&str>| -> String {
            assert_eq!(text.lines().filter(|l| l.starts_with(name)).count(), if name == "Seccomp" { 2 } else { 1 }, "{name}");
            let own = |l: &str| l.strip_prefix(name).is_some_and(|rest| rest.starts_with([':', ' ']));
            text.lines().filter_map(|l| if own(l) { to.map(String::from) } else { Some(l.into()) }).map(|l| l + "\n").collect()
        };
        for role in ROLES {
            let whole = complete(role);
            for (name, layer) in names {
                for to in [None, Some(format!("{name}:\t7")), Some(format!("{name}:\t0\t0\t0\t1"))] {
                    let seen = Seen { status: change(&whole.status, name, to.as_deref()), ..whole.clone() };
                    assert_eq!(seen.judge(role, Mode::Full), Err(layer), "{role:?}: {name} as {to:?}");
                }
            }
            for name in limits {
                if name == "Max cpu time" && role.cpu_seconds().is_none() {
                    continue;
                }
                let right = whole.limits.lines().find_map(|l| l.strip_prefix(name)).unwrap().split_whitespace().next().unwrap();
                let one_more = right.parse::<u64>().unwrap() + 1;
                let wrong = [
                    None,
                    Some(format!("{name:<26}unlimited            unlimited            x")),
                    Some(format!("{name:<26}{right:<21}unlimited            x")),
                    Some(format!("{name:<26}{one_more:<21}{one_more:<21}x")),
                ];
                for to in wrong {
                    let seen = Seen { limits: change(&whole.limits, name, to.as_deref()), ..whole.clone() };
                    assert_eq!(seen.judge(role, Mode::Full), Err(Layer::Limits), "{role:?}: {name} as {to:?}");
                }
            }
            assert_eq!(Seen { empty_root: false, ..whole.clone() }.judge(role, Mode::Full), Err(Layer::Root));
            for open in [&["0", "1", "2", "3"][..], &["0", "1", "2", "3", "4", "5"]] {
                let open = open.iter().map(|s| s.to_string()).collect();
                assert_eq!(Seen { open, ..whole.clone() }.judge(role, Mode::Full), Err(Layer::Descriptors));
            }
            for media in ["", "flags:\t0100001\n", "flags:\t0100002\n"] {
                assert_eq!(Seen { media: media.into(), ..whole.clone() }.judge(role, Mode::Full), Err(Layer::ReadOnlyMedia), "{media:?}");
            }
        }
    }

    /// Only a kernel that has no line for it may leave it out.
    #[test]
    fn an_old_kernel_may_be_silent_about_new_privileges() {
        assert_eq!(kernel_version("4.9.170\n"), Some((4, 9)));
        assert_eq!(kernel_version("6.18-rc1"), Some((6, 18)));
        assert_eq!(kernel_version("unknown"), None);
        let mut old = Seen { shows_new_privileges: false, ..complete(Role::Play) };
        old.status = old.status.replace("NoNewPrivs:\t1\n", "");
        assert_eq!(old.judge(Role::Play, Mode::Full), Ok(()));
        old.status = old.status.replace("Seccomp:\t2\n", "Seccomp:\t0\n");
        assert_eq!(old.judge(Role::Play, Mode::Full), Err(Layer::Filter));
    }

    /// A kernel without seccomp writes no line for it. Such a worker is taken where that is allowed, with every other layer.
    #[test]
    fn a_worker_without_a_filter_is_taken_only_where_allowed_and_only_whole_otherwise() {
        let mut bare = complete(Role::Play);
        bare.status = bare.status.replace("Seccomp:\t2\nSeccomp_filters:\t1\n", "");
        assert_eq!(bare.judge(Role::Play, Mode::Full), Err(Layer::Filter), "not allowed here");
        bare.unfiltered = true;
        assert_eq!(bare.judge(Role::Play, Mode::Full), Err(Layer::Limits), "room for processes that nothing would stop");
        bare.limits = bare.limits.replace("24 ", "8 ");
        assert_eq!(bare.judge(Role::Play, Mode::Full), Ok(()));
        assert_eq!(Seen { empty_root: false, ..bare.clone() }.judge(Role::Play, Mode::Full), Err(Layer::Root));
        assert_eq!(Seen { open: Vec::new(), ..bare.clone() }.judge(Role::Play, Mode::Full), Err(Layer::Descriptors));
        bare.status.push_str("Seccomp:\t0\n");
        assert_eq!(bare.judge(Role::Play, Mode::Full), Err(Layer::Filter), "a kernel that can filter has to");
    }

    #[test]
    fn a_process_that_cannot_be_looked_at_is_not_confirmed() {
        assert_eq!(confirm(i32::MAX, Role::Play, Mode::Full), Err(Layer::NoLook));
        assert_eq!(confirm(i32::MAX, Role::Play, Mode::UnprivilegedForTest), Err(Layer::NoLook));
    }
}
