//! Pocket Media from the package to a playing worker and back, with the real self test at every switch: `src/addons/install.rs`
//! with real jailed workers. What a card's errors and power cuts do is in `src/addons/install_tests.rs`.
//!
//! As in `pocket_media_start`, `POCKET_MEDIA_PACKAGE=<folder>` takes a finished, unpacked arm64 package signed with this
//! test's throwaway key and then wants the whole jail: run it as root with `CAP_SYS_PTRACE`. Without it a small engine built
//! here stands in. This test program is the worker as well.
#![cfg(target_os = "linux")]

use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use pocket_ui::addons::catalog::{app_is_new_enough, SignedList, Version};
use pocket_ui::addons::install::{Checked, Fail, Here, Installed, TRIAL};
use pocket_ui::addons::loader::{vouch, Engine, MANIFEST_FILE, SIGNATURE_FILE};
use pocket_ui::addons::proof::{Manifest, FILES};
use pocket_ui::addons::transport::copy_from_card;
use pocket_ui::pocket_media::ENGINE_FILE;
use pocket_ui::pocket_media_worker::selftest::{run_selftest_unprivileged_for_test, Expected, Failed};
use pocket_ui::pocket_media_worker::worker::{run_worker_entry_unprivileged_for_test, UNPRIVILEGED_TEST_WORKER_ARG, WORKER_ARG};
use pocket_ui::pocket_media_worker::{ffi, run_selftest, run_worker_entry, EngineProofRef};
use pocket_ui::signed_data::sha256_hex;
use serde_json::{json, Value};
use std::ffi::{c_char, c_int, CStr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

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

fn new_enough() -> bool {
    app_is_new_enough(pocket_ui::update::app_version(), Version(1, 1, 0))
}

fn app() -> &'static str {
    if new_enough() { pocket_ui::update::app_version() } else { "1.1.0-beta.1" }
}

/// The worker's check with this test's key, for [`app`]. Packages only exist for arm64; on another machine the engine built
/// here goes by that name.
fn vouch_here(manifest: &[u8], sig: &[u8]) -> Option<EngineProofRef> {
    let proof = if new_enough() {
        vouch(manifest, sig, &key())?
    } else {
        let manifest = Manifest::read(manifest, sig, &key()).ok()?;
        manifest.needs.check_app(app()).ok()?;
        let engine = manifest.engine();
        EngineProofRef { size: engine.size, sha256: engine.sha256.clone(), abi: manifest.needs.engine_abi, target: manifest.needs.target.clone() }
    };
    Some(if cfg!(target_arch = "aarch64") { proof } else { EngineProofRef { target: ffi::TARGET.into(), ..proof } })
}

fn signer() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

fn key() -> [u8; 32] {
    signer().verifying_key().to_bytes()
}

fn sign(raw: &[u8]) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.encode(signer().sign(raw).to_bytes()).into_bytes()
}

fn real_package() -> Option<PathBuf> {
    std::env::var_os("POCKET_MEDIA_PACKAGE").map(PathBuf::from)
}

/// The app's own self test wherever this test may do what the app may; a finished package is never tested with less.
fn play(engine: &Engine) -> Result<(), Failed> {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let rights = status.lines().find_map(|l| l.strip_prefix("CapEff:")).and_then(|v| u64::from_str_radix(v.trim(), 16).ok()).unwrap();
    // SAFETY: a plain system call.
    let whole = unsafe { libc::geteuid() == 0 && rights & 1 << 19 != 0 };
    let report = if real_package().is_some() {
        assert!(whole, "a finished package wants root and CAP_SYS_PTRACE");
        run_selftest(&engine.self_test(), &Expected::ADDON_1_0_CLIP)
    } else if whole {
        run_selftest(&engine.self_test(), &Expected::H264_CLIP)
    } else {
        run_selftest_unprivileged_for_test(&engine.self_test(), &Expected::H264_CLIP)
    };
    println!("self test, whole jail {whole}: {report:?}");
    report.map(|_| ())
}

/// The files of a package in the manifest's order, and that manifest.
type Files = Vec<(&'static str, Vec<u8>)>;

fn good_files() -> Files {
    if let Some(package) = real_package() {
        return FILES.iter().map(|name| (*name, std::fs::read(package.join(name)).unwrap())).collect();
    }
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("engine.so");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pocket_media/engine.c");
    let built = Command::new("cc").args(["-std=gnu11", "-O1", "-shared", "-fPIC"]).arg(source).arg("-o").arg(&out).arg("-lpthread")
        .output().expect("a C compiler (cc), as the stub-core tests use");
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let content = |name: &str| match name {
        ENGINE_FILE => std::fs::read(&out).unwrap(),
        "selftest.mkv" => b"n".to_vec(),
        text => format!("{text}\n").into_bytes(),
    };
    FILES.iter().map(|name| (*name, content(name))).collect()
}

/// A package on the card, with the list that offers it.
struct Offer {
    list: SignedList,
    place: tempfile::TempDir,
    sha256: String,
}

fn offer(version: &str, serial: u64, files: &Files) -> Offer {
    let mut manifest: Value = serde_json::from_slice(include_bytes!("fixtures/addons/manifest.json")).unwrap();
    manifest["version"] = json!(version);
    for (at, (_, bytes)) in files.iter().enumerate() {
        manifest["files"][at]["size"] = json!(bytes.len());
        manifest["files"][at]["sha256"] = json!(sha256_hex(bytes));
    }
    let manifest = match real_package() {
        // The finished package keeps the manifest it came with.
        Some(package) if version == "1.0.0" => std::fs::read(package.join(MANIFEST_FILE)).unwrap(),
        _ => serde_json::to_vec(&manifest).unwrap(),
    };
    let sig = sign(&manifest);
    let mut all: Vec<(&str, &[u8])> = vec![(MANIFEST_FILE, &manifest), (SIGNATURE_FILE, &sig)];
    all.extend(files.iter().map(|(name, bytes)| (*name, &bytes[..])));
    let package = tar_gz(&all);
    let sha256 = sha256_hex(&manifest);
    let mut list: Value = serde_json::from_slice(include_bytes!("fixtures/addons/addons.json")).unwrap();
    list["serial"] = json!(serial);
    list["addons"][0]["version"] = json!(version);
    let p = &mut list["addons"][0]["packages"][0];
    (p["size"], p["sha256"], p["manifest_sha256"]) = (json!(package.len()), json!(sha256_hex(&package)), json!(sha256));
    p["payload"] = json!(files.iter().map(|f| f.1.len()).sum::<usize>());
    let raw = serde_json::to_vec(&list).unwrap();
    let list = SignedList::read(&raw, &sign(&raw), &key()).unwrap();
    let place = tempfile::tempdir().unwrap();
    std::fs::write(place.path().join(list.list.packages[0].file_name()), package).unwrap();
    Offer { list, place, sha256 }
}

/// The one form our release script writes.
fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, bytes) in files {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..124].copy_from_slice(b"0000644\x000000000\x000000000\0");
        h[124..136].copy_from_slice(format!("{:011o}\0", bytes.len()).as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[148..156].fill(b' ');
        h[156] = b'0';
        h[257..265].copy_from_slice(b"ustar\x0000");
        h[329..345].copy_from_slice(b"0000000\x000000000\0");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend(h);
        tar.extend_from_slice(bytes);
        tar.resize(tar.len().next_multiple_of(512), 0);
    }
    tar.resize((tar.len() + 1024).next_multiple_of(10 << 10), 0);
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    out.extend(miniz_oxide::deflate::compress_to_vec(&tar, 6));
    out.extend(crc32fast::hash(&tar).to_le_bytes());
    out.extend((tar.len() as u32).to_le_bytes());
    out
}

fn install(here: &Here, offer: &Offer) -> Result<Installed, Fail> {
    let stop = AtomicBool::new(false);
    here.install(&offer.list, false, &mut |p, folder| copy_from_card(p, &[offer.place.path().to_path_buf()], folder, &stop, &|_| {}), &stop)
}

#[test]
fn a_version_is_switched_to_only_after_it_has_played_its_clip() {
    let data = tempfile::tempdir().unwrap();
    let program = std::env::current_exe().unwrap();
    let here = Here::for_test(data.path(), &program, key(), app(), "baseos", play);
    let files = good_files();
    let (a, b) = (offer("1.0.0", 7, &files), offer("1.0.1", 8, &files));
    // Everything about it is signed and right, but it is no engine.
    let mut broken = files.clone();
    broken[7].1 = b"not a library at all".repeat(100);
    let c = offer("1.0.2", 9, &broken);

    assert_eq!(install(&here, &a).unwrap(), Installed::New);
    let session = here.start().unwrap();
    assert_eq!(session.version(), a.sha256);
    assert!(here.confirm(&session, TRIAL).unwrap());
    assert_eq!(install(&here, &b).unwrap(), Installed::New);
    assert_eq!(here.start().unwrap().version(), b.sha256);
    assert_eq!(here.check_again().unwrap(), Checked::Fine);

    let refused = install(&here, &c).unwrap_err();
    assert!(matches!(refused, Fail::SelfTest(_)), "{refused:?}");
    assert_eq!(here.start().unwrap().version(), b.sha256, "the version before goes on");

    // One byte of the active engine is changed on the card: it is noticed, and the last good version takes over.
    let version = std::fs::read_dir(data.path().join("addons/pocket-media")).unwrap().flatten().map(|e| e.path())
        .find(|p| p.to_str().unwrap().contains("/1.0.1-")).unwrap();
    let engine = version.join(ENGINE_FILE);
    let mut bytes = std::fs::read(&engine).unwrap();
    bytes[1000] ^= 1;
    std::fs::write(&engine, bytes).unwrap();
    assert!(here.start().is_err());
    assert_eq!(here.check_again().unwrap(), Checked::WentBack);
    assert_eq!(here.start().unwrap().version(), a.sha256);

    let removed = here.remove().unwrap();
    assert_eq!((removed.left, removed.check_card), (1, false), "the changed engine doesn't prove to be ours");
    assert!(matches!(here.start(), Err(Fail::NotInstalled)));
    assert!(!version.join("SOURCE.txt").exists() && engine.exists());
}

/// The app itself takes nothing signed with this test's key.
#[test]
fn the_apps_own_installer_knows_no_other_key() {
    let data = tempfile::tempdir().unwrap();
    let program = std::env::current_exe().unwrap();
    let a = offer("1.0.0", 7, &good_files());
    assert_eq!(install(&Here::for_test(data.path(), &program, key(), app(), "baseos", play), &a).unwrap(), Installed::New);
    assert!(Here::new(data.path(), &program).start().is_err());
}
