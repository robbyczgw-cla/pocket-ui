//! Pocket Media from the installed add-on on the card to its own clip playing in the jailed worker: the loader
//! (`src/addons/loader.rs`), the worker's own check of the signature, and pocket-core as the worker's program.
//!
//! The package is signed with a throwaway key that only this test knows. `POCKET_MEDIA_PACKAGE=<folder>` takes a finished,
//! unpacked package signed with it (arm64, built with `POCKETUI_VERSION` at least the package's `min_app`) and then wants
//! the whole jail: run it as root with `CAP_SYS_PTRACE`. Without it, a small engine built here stands in. This test program
//! is the worker as well: started with a worker's argument it never gets as far as the test harness.
#![cfg(target_os = "linux")]

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use pocket_ui::addons::catalog::{app_is_new_enough, Invalid, Unfit, Version};
use pocket_ui::addons::channel::{ChannelState, Known, Refusal, Slot};
use pocket_ui::addons::loader::{load, load_for_test, vouch, Engine, NoStart, MANIFEST_FILE, SIGNATURE_FILE};
use pocket_ui::addons::proof::Manifest;
use pocket_ui::fsutil::dirfd::DirFd;
use pocket_ui::pocket_media::ENGINE_FILE;
use pocket_ui::pocket_media_worker::seal::SealError;
use pocket_ui::pocket_media_worker::selftest::{run_selftest_unprivileged_for_test, Expected, Failed, Report};
use pocket_ui::pocket_media_worker::worker::{run_worker_entry_unprivileged_for_test, Error, UNPRIVILEGED_TEST_WORKER_ARG, WORKER_ARG};
use pocket_ui::pocket_media_worker::{
    ffi, jail, run_selftest, run_worker_entry, seal_file_to_memfd, seal_proof_memfd, EngineProofRef, MediaWorker, Role, Start,
};
use pocket_ui::signed_data::sha256_hex;
use serde_json::{json, Value};
use std::ffi::{c_char, c_int, CStr};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// Runs before `main`, on the first thread, as pocket-core's entry does.
#[used]
#[unsafe(link_section = ".init_array")]
static WORKER: extern "C" fn(c_int, *const *const c_char, *const *const c_char) = {
    extern "C" fn enter(argc: c_int, argv: *const *const c_char, _: *const *const c_char) {
        // SAFETY: the loader passes the arguments of `main`.
        let arg = if argc > 1 { unsafe { CStr::from_ptr(*argv.add(1)) }.to_bytes() } else { b"" };
        if arg == WORKER_ARG.as_bytes() {
            run_worker_entry(vouch_here)
        } else if arg == UNPRIVILEGED_TEST_WORKER_ARG.as_bytes() {
            run_worker_entry_unprivileged_for_test(vouch_here)
        }
    }
    enter
};

/// Add-ons exist for apps from this version on.
const FIRST_APP: Version = Version(1, 1, 0);

/// Whether this build is new enough for an add-on by its own version.
fn new_enough() -> bool {
    app_is_new_enough(pocket_ui::update::app_version(), FIRST_APP)
}

/// The app version this test stands for: its own, or the first test build with add-ons while its own is older.
fn app() -> &'static str {
    if new_enough() { pocket_ui::update::app_version() } else { "1.1.0-beta.1" }
}

/// pocket-core's own check, with this test's key. A build too old for add-ons would refuse every one of them, so there the
/// same questions are asked for [`app`].
fn vouch_as_app(manifest: &[u8], sig: &[u8]) -> Option<EngineProofRef> {
    if new_enough() {
        return vouch(manifest, sig, &key());
    }
    let manifest = Manifest::read(manifest, sig, &key()).ok()?;
    manifest.needs.check_app(app()).ok()?;
    let (engine, needs) = (manifest.engine(), &manifest.needs);
    Some(EngineProofRef { size: engine.size, sha256: engine.sha256.clone(), abi: needs.engine_abi, target: needs.target.clone() })
}

/// Packages only exist for arm64; on another machine the engine built here goes by that name.
fn vouch_here(manifest: &[u8], sig: &[u8]) -> Option<EngineProofRef> {
    let proof = vouch_as_app(manifest, sig)?;
    Some(if cfg!(target_arch = "aarch64") { proof } else { EngineProofRef { target: ffi::TARGET.into(), ..proof } })
}

fn signer() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

fn key() -> [u8; 32] {
    signer().verifying_key().to_bytes()
}

fn signature(by: &SigningKey, raw: &[u8]) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.encode(by.sign(raw).to_bytes()).into_bytes()
}

fn read_manifest(raw: &[u8]) -> Value {
    serde_json::from_slice(raw).unwrap()
}

/// An installed version in a folder of its own, free to be damaged.
struct Card {
    dir: tempfile::TempDir,
}

fn real_package() -> Option<PathBuf> {
    std::env::var_os("POCKET_MEDIA_PACKAGE").map(PathBuf::from)
}

/// What has to come out of the package's clip.
fn expected() -> &'static Expected {
    if real_package().is_some() { &Expected::ADDON_1_0_CLIP } else { &Expected::H264_CLIP }
}

fn built_engine() -> &'static [u8] {
    static ENGINE: OnceLock<Vec<u8>> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("engine.so");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pocket_media/engine.c");
        let built = Command::new("cc").args(["-std=gnu11", "-O1", "-shared", "-fPIC"]).arg(source).arg("-o").arg(&out).arg("-lpthread")
            .output().expect("a C compiler (cc), as the stub-core tests use");
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        std::fs::read(out).unwrap()
    })
}

impl Card {
    fn new() -> Card {
        let card = Card { dir: tempfile::tempdir().unwrap() };
        if let Some(package) = real_package() {
            assert!(new_enough(), "build this test with POCKETUI_VERSION=1.1.0-beta.1 or newer");
            for file in [MANIFEST_FILE, SIGNATURE_FILE, ENGINE_FILE, "selftest.mkv"] {
                std::fs::copy(package.join(file), card.path(file)).unwrap();
            }
            return card;
        }
        std::fs::write(card.path(ENGINE_FILE), built_engine()).unwrap();
        std::fs::write(card.path("selftest.mkv"), "n").unwrap();
        let mut manifest = read_manifest(include_bytes!("fixtures/addons/manifest.json"));
        for (at, file) in [(7, ENGINE_FILE), (8, "selftest.mkv")] {
            let bytes = std::fs::read(card.path(file)).unwrap();
            manifest["files"][at]["size"] = json!(bytes.len());
            manifest["files"][at]["sha256"] = json!(sha256_hex(&bytes));
        }
        card.sign(&manifest);
        card
    }

    fn path(&self, file: &str) -> PathBuf {
        self.dir.path().join(file)
    }

    fn manifest(&self) -> Vec<u8> {
        std::fs::read(self.path(MANIFEST_FILE)).unwrap()
    }

    fn sign(&self, manifest: &Value) {
        let raw = serde_json::to_vec(manifest).unwrap();
        std::fs::write(self.path(SIGNATURE_FILE), signature(&signer(), &raw)).unwrap();
        std::fs::write(self.path(MANIFEST_FILE), raw).unwrap();
    }

    fn change_a_byte(&self, file: &str, at: usize) {
        let mut bytes = std::fs::read(self.path(file)).unwrap();
        bytes[at] ^= 1;
        std::fs::write(self.path(file), bytes).unwrap();
    }

    fn folder(&self) -> DirFd {
        DirFd::open_root_no_follow(self.dir.path()).unwrap()
    }

    fn load(&self) -> Result<Engine, NoStart> {
        self.load_from(&std::env::current_exe().unwrap(), &knows(&[]), "baseos")
    }

    fn load_from(&self, program: &Path, known: &Known, host: &str) -> Result<Engine, NoStart> {
        load_for_test(&self.folder(), program, known, &key(), app(), host)
    }

    fn refused(&self) -> NoStart {
        refusal(self.load())
    }

    /// Where the worker stops by itself when it is given exactly what is on the card, without the loader in between.
    fn worker_stops_at(&self) -> jail::Step {
        let sealed = |file: &str| {
            let bytes = std::fs::read(self.path(file)).unwrap();
            seal_file_to_memfd(&File::open(self.path(file)).unwrap(), bytes.len() as u64, &sha256_hex(&bytes)).unwrap()
        };
        let proof = seal_proof_memfd(&self.manifest(), &std::fs::read(self.path(SIGNATURE_FILE)).unwrap()).unwrap();
        let clip = File::open(self.path("selftest.mkv")).unwrap();
        let (engine, program) = (sealed(ENGINE_FILE), std::env::current_exe().unwrap());
        match MediaWorker::start_unprivileged_for_test(&Start::new(Role::SelfTest, &program, &engine, &proof, &clip)) {
            Err(Error::Jail(failure)) => failure.step,
            Err(e) => panic!("{e:?}"),
            Ok(_) => panic!("the worker took it"),
        }
    }
}

fn refusal(loaded: Result<Engine, NoStart>) -> NoStart {
    loaded.err().expect("it was loaded")
}

/// A card that has seen one list, which blocks these versions.
fn knows(blocked: &[String]) -> Known {
    let state = ChannelState { serial: 7, list_sha256: sha256_hex(b"list"), revoked: blocked.iter().cloned().collect() };
    Known::new([Slot::Good(state.clone()), Slot::Good(state)], Ok(Vec::new()))
}

/// Only root can give a worker its own user, and only with `CAP_SYS_PTRACE` can it look at that user's process.
fn whole_jail_possible() -> bool {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let rights = status.lines().find_map(|l| l.strip_prefix("CapEff:")).and_then(|v| u64::from_str_radix(v.trim(), 16).ok()).unwrap();
    // SAFETY: a plain system call.
    unsafe { libc::geteuid() == 0 && rights & 1 << 19 != 0 }
}

/// The app's own self test wherever this test may do what the app may; a finished package is never tested with less.
fn play(engine: &Engine) -> Result<Report, Failed> {
    if whole_jail_possible() || real_package().is_some() {
        run_selftest(&engine.self_test(), expected())
    } else {
        run_selftest_unprivileged_for_test(&engine.self_test(), expected())
    }
}

#[test]
fn the_installed_add_on_plays_its_own_clip() {
    let card = Card::new();
    let bin = card.path("bin");
    let program = bin.join("pocket-core");
    std::fs::create_dir(&bin).unwrap();
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let engine = card.load_from(&program, &knows(&[]), "baseos").unwrap();

    let start = engine.self_test();
    let libraries = format!("{}/lib:/usr/lib:/usr/lib/aarch64-linux-gnu", card.dir.path().display());
    assert_eq!(start.library_path.unwrap(), libraries.as_str(), "beside the program and in the system, whatever the environment says");
    let copy = std::fs::read_link(start.program).unwrap();
    assert!(copy.to_str().unwrap().starts_with("/memfd:pocket-media"), "{copy:?}: pidof would take it for a game");
    assert!(std::fs::OpenOptions::new().write(true).open(start.program).and_then(|f| f.set_len(1)).is_err(), "the program can still be changed");

    // Everything on the card is broken from here on. None of it is needed any more.
    for file in [ENGINE_FILE, MANIFEST_FILE, SIGNATURE_FILE, "selftest.mkv", "bin/pocket-core"] {
        std::fs::write(card.path(file), "broken").unwrap();
    }
    for round in 1..=2 {
        let report = play(&engine).unwrap_or_else(|e| panic!("round {round}: {e:?}"));
        println!("round {round}, whole jail {}: {report:?}", whole_jail_possible());
    }
}

#[test]
fn a_foreign_signature_stops_the_loader_and_the_worker() {
    let card = Card::new();
    assert!(matches!(refusal(load(&card.folder(), &std::env::current_exe().unwrap(), &knows(&[]))), NoStart::Manifest(Invalid::Signature)),
        "the app itself trusts this test's key");
    std::fs::write(card.path(SIGNATURE_FILE), signature(&SigningKey::from_bytes(&[43; 32]), &card.manifest())).unwrap();
    assert!(matches!(card.refused(), NoStart::Manifest(Invalid::Signature)));
    assert_eq!(card.worker_stops_at(), jail::Step::Proof);

    let card = Card::new();
    card.change_a_byte(MANIFEST_FILE, 20);
    assert!(matches!(card.refused(), NoStart::Manifest(Invalid::Signature)));
    assert_eq!(card.worker_stops_at(), jail::Step::Proof);
}

#[test]
fn a_blocked_version_is_not_loaded() {
    let (card, program) = (Card::new(), std::env::current_exe().unwrap());
    let blocked = knows(&[sha256_hex(&card.manifest())]);
    assert!(matches!(refusal(card.load_from(&program, &blocked, "baseos")), NoStart::Channel(Refusal::Blocked)));
    let lost = Known::new([Slot::Empty, Slot::Damaged], Ok(Vec::new()));
    assert!(matches!(refusal(card.load_from(&program, &lost, "baseos")), NoStart::Channel(Refusal::Repair)), "nobody knows what is blocked");
    assert!(card.load_from(&program, &knows(&[sha256_hex(b"another")]), "baseos").is_ok());
}

#[test]
fn one_changed_byte_of_the_engine_stops_the_loader_and_the_worker() {
    let len = std::fs::metadata(Card::new().path(ENGINE_FILE)).unwrap().len() as usize;
    for at in [0, len / 2, len - 1] {
        let card = Card::new();
        card.change_a_byte(ENGINE_FILE, at);
        assert!(matches!(card.refused(), NoStart::File(ENGINE_FILE, SealError::Hash)), "byte {at}");
        assert_eq!(card.worker_stops_at(), jail::Step::Engine, "byte {at}");
    }
}

#[test]
fn a_file_that_is_missing_longer_or_a_link_is_not_loaded() {
    let engine = |card: &Card| card.path(ENGINE_FILE);
    let card = Card::new();
    let mut longer = std::fs::read(engine(&card)).unwrap();
    longer.push(0);
    std::fs::write(engine(&card), longer).unwrap();
    assert!(matches!(card.refused(), NoStart::File(ENGINE_FILE, SealError::Size)));

    let card = Card::new();
    std::fs::rename(engine(&card), card.path("elsewhere")).unwrap();
    assert!(matches!(card.refused(), NoStart::Card(_)));
    std::os::unix::fs::symlink(card.path("elsewhere"), engine(&card)).unwrap();
    assert!(matches!(card.refused(), NoStart::Card(_)), "the right bytes, but behind a link");

    let card = Card::new();
    card.change_a_byte("selftest.mkv", 0);
    assert!(matches!(card.refused(), NoStart::File("selftest.mkv", SealError::Hash)));
}

#[test]
fn another_system_or_an_older_app_gets_no_engine() {
    let (card, program) = (Card::new(), std::env::current_exe().unwrap());
    for host in ["brick", "rocknix", ""] {
        assert!(matches!(refusal(card.load_from(&program, &knows(&[]), host)), NoStart::Unfit(Unfit::Host)), "{host:?}");
    }
    let older = load_for_test(&card.folder(), &program, &knows(&[]), &key(), "1.0.2", "baseos");
    assert!(matches!(refusal(older), NoStart::Unfit(Unfit::App)));
    let mut manifest = read_manifest(&card.manifest());
    manifest["min_app"] = json!("999.0.0");
    card.sign(&manifest);
    assert!(matches!(card.refused(), NoStart::Unfit(Unfit::App)));
    assert_eq!(card.worker_stops_at(), jail::Step::Proof, "the worker asks for the app's version too");
}

/// What pocket-core asks about an engine: the signed facts, and nothing at all for an app older than the add-on wants.
#[test]
fn the_workers_check_knows_the_apps_own_version() {
    let card = Card::new();
    let sig = std::fs::read(card.path(SIGNATURE_FILE)).unwrap();
    let engine = std::fs::read(card.path(ENGINE_FILE)).unwrap();
    let facts = EngineProofRef {
        size: engine.len() as u64,
        sha256: sha256_hex(&engine),
        abi: ffi::PM_ABI,
        target: "linux-aarch64-glibc2.17".into(),
    };
    assert_eq!(vouch(&card.manifest(), &sig, &key()), new_enough().then_some(facts.clone()));
    assert_eq!(vouch_as_app(&card.manifest(), &sig), Some(facts));
    assert_eq!(vouch(&card.manifest(), &sig, &pocket_ui::signed_data::PUBLIC_KEY), None);
}

/// The program runs from memory or not at all.
#[test]
fn without_a_program_there_is_no_engine() {
    let card = Card::new();
    for program in [card.path("bin/pocket-core"), PathBuf::from("bin/pocket-core"), card.path("a:b/bin/pocket-core")] {
        assert!(matches!(refusal(card.load_from(&program, &knows(&[]), "baseos")), NoStart::Program(_)), "{program:?}");
    }
}

/// The real program answers to the worker's argument, and knows no key but ours. As another user than root it gives up a
/// step earlier.
#[test]
fn pocket_core_is_a_worker_that_refuses_this_tests_key() {
    let card = Card::new();
    let engine = card.load_from(Path::new(env!("CARGO_BIN_EXE_pocket-core")), &knows(&[]), "baseos").unwrap();
    let step = match run_selftest(&engine.self_test(), expected()) {
        Err(Failed::Worker(Error::Jail(failure))) => failure.step,
        other => panic!("{other:?}"),
    };
    // SAFETY: a plain system call.
    let root = unsafe { libc::geteuid() } == 0;
    assert_eq!(step, if root { jail::Step::Proof } else { jail::Step::Privileges });
}
