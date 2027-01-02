//! Pocket Media's worker (`src/pocket_media_worker/`) as a real process: a small engine built here goes through a sealed
//! memory file, the jail and the channel. This test program is the worker as well: started with a worker's argument it never
//! gets as far as the test harness.
//!
//! Most tests use the jail that works without root. What the app itself gets is tested by the two `the_app_...` tests.
#![cfg(target_os = "linux")]

use pocket_ui::pocket_media::identity::{Kind, Media};
use pocket_ui::pocket_media_host::engine::{Engine, Live};
use pocket_ui::pocket_media_host::session::MediaDecoder;
use pocket_ui::pocket_media_worker::ffi::{self, Refusal};
use pocket_ui::pocket_media_worker::ipc::{Op, Pcm, Reply};
use pocket_ui::pocket_media_worker::jail;
use pocket_ui::pocket_media_worker::seal::{read_proof, SealError, ALL_SEALS};
use pocket_ui::pocket_media_worker::selftest::{run_selftest_unprivileged_for_test, Expected, Failed, Wrong};
use pocket_ui::pocket_media_worker::worker::{
    run_worker_entry_unprivileged_for_test, Ending, Error, Step, UNPRIVILEGED_TEST_WORKER_ARG, WORKER_ARG,
};
use pocket_ui::pocket_media_worker::{
    run_selftest, run_worker_entry, seal_file_to_memfd, seal_proof_memfd, verify_sealed_fd, EngineProofRef, MediaWorker, Role, SealedMemfd, Start,
};
use sha2::{Digest, Sha256};
use std::ffi::{c_char, c_int, CStr};
use std::fs::File;
use std::io::Write;
use std::mem::offset_of;
use std::os::fd::{AsFd, AsRawFd, FromRawFd};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// Runs before `main`, on the first thread, as the entry in a real program would.
#[used]
#[unsafe(link_section = ".init_array")]
static WORKER: extern "C" fn(c_int, *const *const c_char, *const *const c_char) = {
    extern "C" fn enter(argc: c_int, argv: *const *const c_char, _: *const *const c_char) {
        // SAFETY: the loader passes the arguments of `main`.
        let arg = if argc > 1 { unsafe { CStr::from_ptr(*argv.add(1)) }.to_bytes() } else { b"" };
        if arg == WORKER_ARG.as_bytes() {
            if let Some(notes) = Notes::in_worker() {
                notes.0[PID].store(std::process::id(), SeqCst);
                if notes.0[LIE].load(SeqCst) == 1 {
                    claim_to_be_ready(&notes);
                }
            }
            run_worker_entry(vouch)
        } else if arg == UNPRIVILEGED_TEST_WORKER_ARG.as_bytes() {
            run_worker_entry_unprivileged_for_test(vouch)
        }
    }
    enter
};

/// Numbers a worker and its test share, in a mapped file. The file's name takes the place of the loader's search path, the
/// only thing a worker is told.
struct Notes(&'static [AtomicU32; 3]);
const PID: usize = 0;
const LIE: usize = 1;
const REQUESTS: usize = 2;

impl Notes {
    const NAME: &str = "pocket-notes";

    fn create(dir: &Path) -> (PathBuf, Notes) {
        let path = dir.join(Notes::NAME);
        std::fs::write(&path, [0; 12]).unwrap();
        let notes = Notes::map(&path);
        (path, notes)
    }

    fn in_worker() -> Option<Notes> {
        let path = PathBuf::from(std::env::var_os("LD_LIBRARY_PATH")?);
        path.ends_with(Notes::NAME).then(|| Notes::map(&path))
    }

    fn map(path: &Path) -> Notes {
        let file = File::options().read(true).write(true).open(path).unwrap();
        // SAFETY: the file holds three numbers, and the mapping is never taken away.
        unsafe {
            let at = libc::mmap(std::ptr::null_mut(), 12, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, file.as_raw_fd(), 0);
            assert_ne!(at, libc::MAP_FAILED);
            Notes(&*at.cast())
        }
    }
}

/// A worker that says it is ready with half a jail: a filter that allows everything, no new files, the right descriptors.
/// It counts the requests it gets.
fn claim_to_be_ready(notes: &Notes) -> ! {
    let mut allow = libc::sock_filter { code: (libc::BPF_RET | libc::BPF_K) as u16, jt: 0, jf: 0, k: libc::SECCOMP_RET_ALLOW };
    let program = libc::sock_fprog { len: 1, filter: &mut allow };
    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    let mut ready = Reply::default();
    ready.start(Op::Ready, 0, ffi::PM_OK);
    let ready = ready.bytes();
    let mut request = [0u8; 64];
    // SAFETY: system calls on this process's own state; every buffer outlives its call.
    unsafe {
        for fd in 5..64 {
            libc::close(fd);
        }
        let jailed = libc::setrlimit(libc::RLIMIT_NOFILE, &none) == 0
            && libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &program) == 0;
        if !jailed {
            libc::_exit(1);
        }
        libc::write(jail::FD_CHANNEL, ready.as_ptr().cast(), ready.len());
        while libc::read(jail::FD_CHANNEL, request.as_mut_ptr().cast(), request.len()) > 0 {
            notes.0[REQUESTS].fetch_add(1, SeqCst);
        }
        libc::_exit(0)
    }
}

const SIGNATURE: &[u8] = b"signed";

/// Stands in for the add-on's signature check: "SIZE HASH ABI TARGET", vouched for by one fixed word.
fn vouch(manifest: &[u8], sig: &[u8]) -> Option<EngineProofRef> {
    let mut words = std::str::from_utf8(manifest).ok()?.split(' ');
    let mut next = || words.next();
    let proof = EngineProofRef { size: next()?.parse().ok()?, sha256: next()?.into(), abi: next()?.parse().ok()?, target: next()?.into() };
    (sig == SIGNATURE).then_some(proof)
}

fn manifest(engine: &[u8]) -> String {
    format!("{} {} {} {}", engine.len(), sha256(engine), ffi::PM_ABI, ffi::TARGET)
}

fn sha256(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn cc(args: &[&str], source: &str, out: &Path) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pocket_media").join(source);
    let built = Command::new("cc").args(["-std=gnu11", "-Wall", "-Wextra", "-Werror", "-O1"]).args(args).arg(source).arg("-o").arg(out)
        .arg("-lpthread").output().expect("a C compiler (cc), as the stub-core tests use");
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
}

fn build(args: &[&str]) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("engine.so");
    cc(&[&["-shared", "-fPIC"], args].concat(), "engine.c", &out);
    std::fs::read(out).unwrap()
}

fn engine() -> &'static [u8] {
    static ENGINE: OnceLock<Vec<u8>> = OnceLock::new();
    ENGINE.get_or_init(|| build(&[]))
}

fn file_with(bytes: &[u8]) -> File {
    let mut f = tempfile::NamedTempFile::new().unwrap();
    f.write_all(bytes).unwrap();
    File::open(f.path()).unwrap()
}

/// Everything a worker needs, for a file of this kind (see `engine.c`).
struct Kit {
    engine: SealedMemfd,
    proof: SealedMemfd,
    media: File,
    program: PathBuf,
}

impl Kit {
    fn new(media: &str) -> Kit {
        Kit::with(engine(), manifest(engine()).as_bytes(), SIGNATURE, media)
    }

    fn with(engine: &[u8], manifest: &[u8], sig: &[u8], media: &str) -> Kit {
        Kit::of(engine, manifest, sig, media.as_bytes())
    }

    fn of(engine: &[u8], manifest: &[u8], sig: &[u8], media: &[u8]) -> Kit {
        Kit {
            engine: seal_file_to_memfd(&file_with(engine), engine.len() as u64, &sha256(engine)).unwrap(),
            proof: seal_proof_memfd(manifest, sig).unwrap(),
            media: file_with(media),
            program: std::env::current_exe().unwrap(),
        }
    }

    fn start(&self, role: Role) -> Start<'_> {
        Start::new(role, &self.program, &self.engine, &self.proof, &self.media)
    }

    fn open(&self) -> MediaWorker {
        let mut w = MediaWorker::start_unprivileged_for_test(&self.start(Role::Play)).unwrap();
        w.open(48_000, 2).unwrap();
        w
    }

    fn refused_at(&self) -> jail::Step {
        match MediaWorker::start_unprivileged_for_test(&self.start(Role::Play)) {
            Err(Error::Jail(f)) => f.step,
            Err(e) => panic!("{e:?}"),
            Ok(_) => panic!("the worker took it"),
        }
    }
}

fn is_gone(pid: i32) -> bool {
    unsafe { libc::kill(pid, 0) != 0 }
}

#[test]
fn the_interface_is_laid_out_as_the_c_compiler_does_it() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("layout");
    cc(&[], "layout.c", &program);
    let c = String::from_utf8(Command::new(program).output().unwrap().stdout).unwrap();
    let mut ours: Vec<String> = Vec::new();
    macro_rules! layout {
        ($c:literal, $t:ident: $($f:ident)*) => {
            ours.push(format!("{} {}", $c, size_of::<ffi::$t>()));
            $(ours.push(format!("{}.{} {}", $c, stringify!($f), offset_of!(ffi::$t, $f)));)*
        };
    }
    layout!("pm_frame", PmFrame: size pts_us dur_us w h pitch sar_num sar_den flags);
    layout!("pm_pcm", PmPcm: size pts_us frames flags);
    layout!("pm_io", PmIo: size ctx length read_at);
    layout!("pm_limits", PmLimits: size max_streams max_chapters max_w max_h max_channels max_rate max_probe max_packet threads);
    layout!("pm_info", PmInfo: size dur_us n_audio n_text n_chapters w h fps_num fps_den rate channels cover_w cover_h format vcodec acodec ccodec title artist);
    layout!("pm_api", PmApi: abi size open info chapter pump video audio text seek select load still close);
    macro_rules! codes {
        ($($n:ident)*) => { $(ours.push(format!("{} {}", stringify!($n), ffi::$n));)* };
    }
    codes!(PM_ABI PM_OK PM_FULL PM_AGAIN PM_EOF PM_ERR_ARG PM_ERR_FORMAT PM_ERR_STREAMS PM_ERR_LIMIT PM_ERR_MEMORY PM_ERR_DECODE PM_ERR_SPACE PM_ERR_NONE);
    assert_eq!(ours, c.lines().collect::<Vec<_>>());
}

#[test]
fn a_sealed_copy_can_never_change_again() {
    let data = vec![7u8; 100_000];
    let sealed = seal_file_to_memfd(&file_with(&data), 100_000, &sha256(&data)).unwrap();
    assert_eq!(unsafe { libc::fcntl(sealed.as_fd().as_raw_fd(), libc::F_GET_SEALS) } & ALL_SEALS, ALL_SEALS);
    let file = File::from(sealed.as_fd().try_clone_to_owned().unwrap());
    let refused = |r: std::io::Result<()>| assert_eq!(r.unwrap_err().raw_os_error(), Some(libc::EPERM));
    refused(file.write_at(b"x", 0).map(drop));
    refused(file.set_len(1));
    refused(file.set_len(200_000));
    assert_eq!(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, libc::F_SEAL_WRITE) }, -1, "the set of seals is closed too");
    verify_sealed_fd(sealed.as_fd(), 100_000, &sha256(&data)).unwrap();
}

#[test]
fn only_the_named_bytes_are_sealed() {
    let data = b"the engine's bytes".to_vec();
    let (len, hash) = (data.len() as u64, sha256(&data));
    let file = file_with(&data);
    assert!(matches!(seal_file_to_memfd(&file, len, &sha256(b"another file")), Err(SealError::Hash)));
    assert!(matches!(seal_file_to_memfd(&file, len + 1, &hash), Err(SealError::Size)), "one byte missing");
    assert!(matches!(seal_file_to_memfd(&file, len - 1, &sha256(&data[..data.len() - 1])), Err(SealError::Size)), "one byte too many");
    assert!(seal_file_to_memfd(&file, len, &hash).is_ok());
}

/// The right bytes are not enough while somebody can still exchange them.
#[test]
fn one_missing_seal_is_one_too_few() {
    let all = [libc::F_SEAL_WRITE, libc::F_SEAL_SHRINK, libc::F_SEAL_GROW, libc::F_SEAL_SEAL];
    let memory = |seals: c_int| {
        let fd = unsafe { libc::memfd_create(c"test".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
        let file = unsafe { File::from_raw_fd(fd) };
        file.write_all_at(b"\x01\0\0\0\x01\0\0\0ms", 0).unwrap();
        assert_eq!(unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, seals) }, 0);
        file
    };
    let hash = sha256(b"\x01\0\0\0\x01\0\0\0ms");
    let full = memory(ALL_SEALS);
    verify_sealed_fd(full.as_fd(), 10, &hash).unwrap();
    assert_eq!(read_proof(full.as_fd()).unwrap(), (b"m".to_vec(), b"s".to_vec()));
    for missing in all {
        let file = memory(ALL_SEALS & !missing);
        assert!(matches!(verify_sealed_fd(file.as_fd(), 10, &hash), Err(SealError::Seals)));
        assert!(matches!(read_proof(file.as_fd()), Err(SealError::Seals)));
    }
    assert!(matches!(verify_sealed_fd(file_with(b"on the card").as_fd(), 11, &sha256(b"on the card")), Err(SealError::Seals)));
}

#[test]
fn every_call_goes_through_the_jail() {
    let kit = Kit::new("nA title");
    let mut w = MediaWorker::start_unprivileged_for_test(&kit.start(Role::Play)).unwrap();
    assert!(matches!(w.info(), Err(Error::Refused(Refusal::Argument))), "nothing is open yet");
    w.open(48_000, 2).unwrap();
    assert!(matches!(w.open(48_000, 2), Err(Error::Refused(Refusal::Argument))), "one worker, one file");

    let info = w.info().unwrap();
    assert_eq!((info.dur_us, info.audio_tracks, info.text_tracks, info.chapters), (Some(1_920_000), 2, 1, 2));
    assert_eq!((info.picture, info.fps, info.sound, info.cover), (Some((64, 36)), Some((25, 1)), Some((44_100, 6)), Some((32, 32))));
    assert_eq!([&info.format, &info.video_codec, &info.audio_codec, &info.cover_codec, &info.title, &info.artist],
        ["matroska,webm", "h264", "aac", "png", "A title", "Nobody"]);
    let chapter = w.chapter(1).unwrap();
    assert_eq!((chapter.text.as_str(), chapter.from_us), ("Chapter 2", 1_000_000));
    assert!(matches!(w.chapter(2), Err(Error::Refused(Refusal::Argument))));

    // Four pictures at once, each in its own slot.
    assert_eq!(w.video(0, 0).unwrap(), Step::Again);
    for _ in 0..4 { assert_eq!(w.pump().unwrap(), Step::Got(())); }
    assert_eq!(w.pump().unwrap(), Step::Full);
    let frames: Vec<_> = (0..4).map(|slot| match w.video(slot, 0).unwrap() { Step::Got(f) => f, s => panic!("{s:?}") }).collect();
    let mut pixels = Vec::new();
    for (n, f) in frames.iter().enumerate() {
        assert_eq!((f.pts_us, f.dur_us, f.w, f.h, f.key), (n as i64 * 40_000, 40_000, 64, 36, n == 0));
        assert!(w.pictures().copy(f, &mut pixels));
        assert_eq!(pixels.len(), 64 * 36 * 4);
        assert!(pixels.chunks(4).enumerate().all(|(i, p)| p == [(i % 64) as u8, (i / 64) as u8, n as u8, 0]), "picture {n}");
    }
    assert!(matches!(w.video(4, 0), Err(Error::Refused(Refusal::Argument))), "there is no fifth slot");
    w.pump().unwrap();
    assert!(matches!(w.video(0, 40).unwrap(), Step::Got(f) if (f.w, f.h) == (32, 18)));

    // 5 pictures long, in pieces of at most 1024.
    let (mut pcm, mut heard) = (Pcm::default(), 0);
    while w.audio(u32::MAX, &mut pcm).unwrap() == Step::Got(()) {
        assert_eq!(pcm.pts_us, heard * 1_000_000 / 48_000);
        assert!(pcm.samples.chunks(2).all(|s| s[0].abs() == 2000 && s[1] == -s[0]));
        heard += pcm.samples.len() as i64 / 2;
    }
    assert_eq!(heard, 5 * 1920);
    match w.text().unwrap() {
        Step::Got(cue) => assert_eq!((cue.text.as_str(), cue.from_us, cue.to_us), ("Line 1\nof ä film", 160_000, 660_000)),
        s => panic!("{s:?}"),
    }

    w.seek(1_000_000).unwrap();
    w.select(Some(1), None).unwrap();
    w.load(1).unwrap();
    w.pump().unwrap();
    assert!(matches!(w.video(2, 0).unwrap(), Step::Got(f) if f.pts_us == 1_000_000));
    assert_eq!(w.audio(1024, &mut pcm).unwrap(), Step::Got(()));
    assert_eq!((pcm.pts_us, pcm.samples[0].abs()), (1_000_000, 500));
    w.select(None, None).unwrap();
    assert!(matches!(w.audio(1024, &mut pcm), Err(Error::Refused(Refusal::Nothing))));
    assert!(matches!(w.seek(-1), Err(Error::Refused(Refusal::Argument))));

    let still = w.still(Some(800_000), 1).unwrap();
    assert_eq!((still.pts_us, still.w), (800_000, 64));
    assert!(matches!(w.still(Some(9_000_000), 1), Err(Error::Refused(Refusal::Nothing))));
    let cover = w.still(None, 3).unwrap();
    assert_eq!((cover.w, cover.h, cover.pts_us), (32, 32, -1));
    assert!(w.pictures().copy(&cover, &mut pixels));
    assert_eq!(pixels[..4], [0, 0, 200, 0]);

    let pid = w.pid();
    w.close().unwrap();
    assert!(is_gone(pid));
}

/// The start the app uses either brings a worker with every layer confirmed or none at all. Which of the two happens here
/// depends on what this test may do: only root can give a worker its own user, and only with `CAP_SYS_PTRACE` can it look at
/// that user's process.
#[test]
fn the_app_gets_a_fully_confirmed_worker_or_none() {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let rights = status.lines().find_map(|l| l.strip_prefix("CapEff:")).and_then(|v| u64::from_str_radix(v.trim(), 16).ok()).unwrap();
    let is_root = unsafe { libc::geteuid() } == 0;
    let may_look = rights & 1 << 19 != 0;
    let kit = Kit::new("n");
    let played = run_selftest(&kit.start(Role::SelfTest), &Expected::H264_CLIP);
    assert_eq!(played.is_ok(), is_root && may_look, "{played:?}");
    for role in [Role::Play, Role::Preload, Role::Probe, Role::SelfTest] {
        let dir = tempfile::tempdir().unwrap();
        let (path, notes) = Notes::create(dir.path());
        let kit = Kit::new("n");
        let started = MediaWorker::start(&Start { library_path: Some(path.as_os_str()), ..kit.start(role) });
        let pid = notes.0[PID].load(SeqCst) as i32;
        assert!(pid > 0, "a process was started");
        match started {
            Ok(mut w) => {
                assert!(is_root && may_look, "{role:?}: confirmed what can't be seen from here");
                assert_eq!(w.pid(), pid);
                let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
                let id = 61401 + role as u32;
                assert!(status.contains(&format!("Uid:\t{id}\t{id}\t{id}\t{id}\n")), "{status}");
                assert_ne!(std::fs::read_link(format!("/proc/{pid}/root")).unwrap(), Path::new("/"));
                w.open(48_000, 2).unwrap();
                assert_eq!(w.pump().unwrap(), Step::Got(()));
                w.close().unwrap();
            }
            Err(Error::Jail(f)) if !is_root => assert_eq!((f.step, f.errno), (jail::Step::Privileges, libc::EPERM), "{role:?}"),
            Err(Error::Open(layer)) if is_root && !may_look => assert_eq!(layer, jail::Layer::NoLook, "{role:?}"),
            Err(e) => panic!("{role:?}: {e:?}"),
        }
        assert!(is_gone(pid), "{role:?}: ended and collected");
    }
}

/// The worker's own word is not enough. This one lacks its limits, its user and its empty root.
#[test]
fn the_app_refuses_a_worker_that_only_says_it_is_ready() {
    let dir = tempfile::tempdir().unwrap();
    let (path, notes) = Notes::create(dir.path());
    notes.0[LIE].store(1, SeqCst);
    let kit = Kit::new("n");
    let started = MediaWorker::start(&Start { library_path: Some(path.as_os_str()), ..kit.start(Role::Play) });
    match started {
        Err(Error::Open(layer)) => assert_eq!(layer, jail::Layer::Limits),
        Err(e) => panic!("{e:?}"),
        Ok(_) => panic!("the app took it"),
    }
    let pid = notes.0[PID].load(SeqCst) as i32;
    assert!(pid > 0 && is_gone(pid), "ended and collected");
    assert_eq!(notes.0[REQUESTS].load(SeqCst), 0, "it was asked to do something");
}

#[test]
fn the_self_test_wants_pictures_sound_text_and_an_end() {
    let run = |media: &str, expected: &Expected| {
        let kit = Kit::new(media);
        run_selftest_unprivileged_for_test(&kit.start(Role::SelfTest), expected)
    };
    let report = run("n", &Expected::H264_CLIP).unwrap();
    assert_eq!((report.pictures, report.sound, report.loudest, report.texts), (48, 48 * 1920, 2000, 3));
    let wrong = |media: &str, expected: &Expected| match run(media, expected) {
        Err(Failed::Result(what, _)) => what,
        other => panic!("{other:?}"),
    };
    assert_eq!(wrong("b", &Expected::H264_CLIP), Wrong::EmptyPicture);
    assert_eq!(wrong("q", &Expected::H264_CLIP), Wrong::Silence);
    assert_eq!(wrong("t", &Expected::H264_CLIP), Wrong::Texts);
    assert_eq!(wrong("n", &Expected { pictures: 49, ..Expected::H264_CLIP }), Wrong::TooFewPictures);
    assert_eq!(wrong("n", &Expected::ADDON_1_0_CLIP), Wrong::Codec);
    assert!(matches!(run("a", &Expected::H264_CLIP), Err(Failed::Worker(Error::Died(Ending::Signal(_))))));
}

/// The engine is as evil as it can be: each of these ends the whole process on the spot.
#[test]
fn the_filter_ends_the_worker_at_the_first_forbidden_call() {
    let attacks = [
        ("o", "open a file"), ("s", "make a socket"), ("c", "connect"), ("k", "fork"), ("x", "start a program"), ("u", "delete a file"),
        ("i", "signal the app"), ("r", "send a descriptor"), ("w", "write to the film"), ("e", "map memory that runs"),
        ("E", "make memory run"), ("M", "map the film"),
    ];
    for (kind, what) in attacks {
        let mut w = Kit::new(kind).open();
        match w.pump() {
            Err(Error::Died(Ending::Signal(libc::SIGSYS))) => {}
            other => panic!("the engine could {what}: {other:?}"),
        }
        assert!(matches!(w.pump(), Err(Error::Gone)));
    }
}

#[test]
fn both_codes_for_a_foreign_format_mean_not_playable() {
    for (kind, refusal) in [("f", Refusal::Format), ("l", Refusal::Limit)] {
        let kit = Kit::new(kind);
        let mut w = MediaWorker::start_unprivileged_for_test(&kit.start(Role::Probe)).unwrap();
        match w.open(48_000, 0) {
            Err(Error::Refused(r)) => assert!(r == refusal && r.unsupported(), "{r:?}"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(w.pump(), Err(Error::Refused(Refusal::Argument))), "the worker is still there");
    }
}

/// The engine says the same to AV1, and without a decoder to H.265, as to a picture that is too large, and to DTS as to a damaged
/// file. The worker looks itself, inside its jail and with nothing but the film it has, and lives on.
#[test]
fn the_jailed_worker_says_which_codec_is_missing() {
    let film = |answer: u8, name: &str| [&[0x1a, 0x45, 0xdf, 0xa3, answer][..], &[0; 300], &[0x86, 0x80 | name.len() as u8], name.as_bytes(), &[0; 50]].concat();
    let hevc = build(&["-DHEVC"]);
    let cases = [
        (engine(), film(b'l', "V_MPEGH/ISO/HEVC"), Refusal::NoHevc), (engine(), film(b'f', "V_AV1"), Refusal::VideoCodec),
        (engine(), film(b'f', "A_DTS"), Refusal::SoundCodec), (engine(), film(b'l', "V_MPEG4/ISO/AVC"), Refusal::Limit),
        (engine(), film(b'f', "V_MPEG4/ISO/AVC"), Refusal::Format),
        // With a decoder for it, H.265 is no missing thing: what the engine said stands.
        (&hevc, film(b'l', "V_MPEGH/ISO/HEVC"), Refusal::Limit), (&hevc, film(b'f', "V_AV1"), Refusal::VideoCodec),
        // The engine's own word for a picture too large for it, whatever the film holds.
        (&hevc, film(b'z', "V_MPEGH/ISO/HEVC"), Refusal::TooLarge),
    ];
    for (engine, media, refusal) in cases {
        let kit = Kit::of(engine, manifest(engine).as_bytes(), SIGNATURE, &media);
        let mut w = MediaWorker::start_unprivileged_for_test(&kit.start(Role::Play)).unwrap();
        match w.open(48_000, 0) {
            Err(Error::Refused(r)) => assert!(r == refusal && r.unsupported(), "{r:?} for {refusal:?}"),
            other => panic!("{other:?} for {refusal:?}"),
        }
        assert!(matches!(w.pump(), Err(Error::Refused(Refusal::Argument))), "the worker is still there");
    }
}

/// H.265 with more pixels than 1280×720 drops pictures on the small handhelds, so only the faster ones play it. Other codecs go
/// by the engine's limit alone. Upright films count the same as wide ones.
#[test]
fn a_picture_too_large_for_the_device_is_refused_when_the_film_opens() {
    let media = Media { kind: Kind::Video, root: "card".into(), rel: "film.mkv".into(), size: 1, mtime: 0, mark: "0".into() };
    let cases = [
        ("H1280x720", false, true), ("H720x1080", false, true), ("H1280x738", false, false), ("H1920x800", false, false),
        ("H1920x1080", false, false), ("H1920x1080", true, true), ("G1920x1080", false, true),
        ("H720x1280", false, true), ("H1080x1920", false, false), ("H1080x1920", true, true), ("G1080x1920", false, true),
    ];
    for (film, large_hevc, plays) in cases {
        let kit = Kit::of(engine(), manifest(engine()).as_bytes(), SIGNATURE, film.as_bytes());
        let worker = MediaWorker::start_unprivileged_for_test(&kit.start(Role::Play)).unwrap();
        let mut engine = Engine::new(worker, media.clone(), None, Live::default(), large_hevc);
        engine.open(48_000, 2).unwrap();
        match engine.info() {
            Ok(_) => assert!(plays, "{film} {large_hevc}"),
            Err(Error::Refused(Refusal::TooLarge)) => assert!(!plays, "{film} {large_hevc}"),
            Err(e) => panic!("{e:?} for {film}"),
        }
    }
}

/// A constructor runs inside `dlopen`, before any check of the interface could say no.
#[test]
fn an_engine_nobody_vouched_for_is_never_loaded() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::set_permissions(dir.path(), PermissionsExt::from_mode(0o777)).unwrap();
    let mark = dir.path().join("loaded");
    let marking = build(&[&format!("-DMARK=\"{}\"", mark.display())]);
    let right = manifest(&marking);
    let refused = |manifest: &str, sig: &[u8]| Kit::with(&marking, manifest.as_bytes(), sig, "n").refused_at();
    assert_eq!(refused(&manifest(engine()), SIGNATURE), jail::Step::Engine, "a good manifest for another engine");
    assert_eq!(refused(&right.replacen(&sha256(&marking), &sha256(b"x"), 1), SIGNATURE), jail::Step::Engine, "the right size alone");
    assert_eq!(refused(&right, b"forged"), jail::Step::Proof);
    assert_eq!(refused(&right.replace(" 1 ", " 2 "), SIGNATURE), jail::Step::Proof, "another interface");
    assert_eq!(refused(&right.replace(ffi::TARGET, "linux-riscv64"), SIGNATURE), jail::Step::Proof, "another system");
    assert!(!mark.exists(), "the constructor ran");
    // The same library with the right papers: the mark works.
    MediaWorker::start_unprivileged_for_test(&Kit::with(&marking, right.as_bytes(), SIGNATURE, "n").start(Role::Play)).unwrap();
    assert!(mark.exists());
}

#[test]
fn an_engine_with_another_interface_is_not_used() {
    for flag in ["-DOTHER_ABI", "-DANY_ABI"] {
        let other = build(&[flag]);
        assert_eq!(Kit::with(&other, manifest(&other).as_bytes(), SIGNATURE, "n").refused_at(), jail::Step::Interface, "{flag}");
    }
}

#[test]
fn an_engine_may_not_bring_another_library_along() {
    let two = build(&["-Wl,--no-as-needed", "-lresolv"]);
    assert_eq!(Kit::with(&two, manifest(&two).as_bytes(), SIGNATURE, "n").refused_at(), jail::Step::Load);
}

/// Answers that would send the app outside its memory, or that no film can give.
#[test]
fn an_impossible_answer_ends_the_worker() {
    let after_a_pump = |kind: &str, call: fn(&mut MediaWorker) -> Option<Error>| {
        let mut w = Kit::new(kind).open();
        if kind != "9" { w.pump().unwrap(); }
        let pid = w.pid();
        assert!(matches!(call(&mut w), Some(Error::Protocol)), "kind {kind}");
        assert!(is_gone(pid));
    };
    after_a_pump("1", |w| w.video(0, 0).err());
    after_a_pump("2", |w| w.video(0, 0).err());
    after_a_pump("3", |w| w.info().err());
    after_a_pump("4", |w| w.video(0, 0).err());
    after_a_pump("5", |w| w.audio(1024, &mut Pcm::default()).err());
    after_a_pump("9", |w| w.pump().err());
}

#[test]
fn a_worker_that_hangs_is_ended_and_collected() {
    let kit = Kit::new("h");
    let (short, long) = (Duration::from_secs(1), Duration::from_secs(10));
    // Once too long for a single answer, once for the whole life.
    for (answer_within, total) in [(short, None), (long, Some(2 * short))] {
        let mut w = MediaWorker::start_unprivileged_for_test(&Start { answer_within, total, ..kit.start(Role::Play) }).unwrap();
        w.open(48_000, 0).unwrap();
        let (pid, began) = (w.pid(), Instant::now());
        assert!(matches!(w.pump(), Err(Error::Timeout)));
        assert!(began.elapsed() < Duration::from_secs(4), "{:?}", began.elapsed());
        assert!(is_gone(pid));
    }
}

#[test]
fn a_dropped_worker_leaves_nothing_behind() {
    let w = Kit::new("n").open();
    let pid = w.pid();
    drop(w);
    assert!(is_gone(pid));
}

/// The signal is sent as the thread goes, which can be a moment after it has been joined: until then the worker answers.
#[test]
fn the_worker_dies_with_the_thread_that_started_it() {
    let mut w = std::thread::spawn(|| Kit::new("n").open()).join().unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    let ended = loop {
        match w.pump() {
            Ok(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(5)),
            ended => break ended,
        }
    };
    assert!(matches!(ended, Err(Error::Died(Ending::Signal(libc::SIGKILL)))), "{ended:?}");
}

/// One file wants 400 MB. It doesn't get them, and the next worker doesn't notice.
#[test]
fn a_file_cannot_eat_the_memory() {
    let mut playing = Kit::new("n").open();
    let mut w = MediaWorker::start_unprivileged_for_test(&Kit::new("m").start(Role::Preload)).unwrap();
    assert!(matches!(w.open(48_000, 0), Err(Error::Refused(Refusal::Memory))));
    assert_eq!(playing.pump().unwrap(), Step::Got(()));
}

/// This process has a full environment. None of it reaches the worker, and a worker that finds more than the loader's search
/// path stops.
#[test]
fn the_environment_is_empty() {
    assert!(std::env::vars_os().count() > 1);
    let kit = Kit::new("n");
    let path = std::ffi::OsStr::new("/usr/lib/pocket-test");
    MediaWorker::start_unprivileged_for_test(&Start { library_path: Some(path), ..kit.start(Role::Play) }).unwrap();
    let by_hand = |parent: u32, name: &str| {
        let mut cmd = Command::new(&kit.program);
        cmd.args([UNPRIVILEGED_TEST_WORKER_ARG, "play", &parent.to_string()]).env_clear().env(name, "/nowhere");
        cmd.status().unwrap().code()
    };
    let me = std::process::id();
    for name in ["GCONV_PATH", "GLIBC_TUNABLES", "LD_AUDIT", "PATH"] {
        assert_eq!(by_hand(me, name), Some(64 + jail::Step::Environment as i32), "{name}");
    }
    assert_eq!(by_hand(me + 1, "LD_LIBRARY_PATH"), Some(64 + jail::Step::Parent as i32), "the app is not its parent");
    assert_eq!(by_hand(me, "LD_LIBRARY_PATH"), Some(64 + jail::Step::Descriptors as i32), "started by hand, without any files");
}

/// The card's file may change or go once it is sealed; the film may not be open for writing.
#[test]
fn the_worker_plays_what_was_sealed_and_only_reads_the_film() {
    let dir = tempfile::tempdir().unwrap();
    let on_card = dir.path().join("engine.so");
    std::fs::write(&on_card, engine()).unwrap();
    let sealed = seal_file_to_memfd(&File::open(&on_card).unwrap(), engine().len() as u64, &sha256(engine())).unwrap();
    std::fs::write(&on_card, b"something else").unwrap();
    let mut kit = Kit { engine: sealed, ..Kit::new("n") };
    assert_eq!(kit.open().pump().unwrap(), Step::Got(()));
    let film = dir.path().join("film");
    std::fs::write(&film, "n").unwrap();
    kit.media = File::options().read(true).write(true).open(&film).unwrap();
    assert_eq!(kit.refused_at(), jail::Step::Descriptors);
}
