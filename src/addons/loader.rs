//! From an installed add-on on the card to everything a worker is started with ([`crate::pocket_media_worker`]).
//!
//! [`load`] runs once per session, off the UI thread. It checks the signed manifest against this app, this system and the
//! blocked versions, then takes the engine, the manifest and the app's own player program into sealed memory. From there on
//! nothing is read from the card again: a file that is changed, exchanged or removed later makes no difference. If any
//! step fails there is no engine, and no other way to one.
//!
//! [`run_worker`] is the other end: the first thing `pocket-core --media-worker` calls. The worker doesn't rely on any of
//! the checks above and asks [`vouch`] itself before it loads the engine.

use super::catalog::{Invalid, Unfit, MAX_SIG};
use super::channel::{Known, Refusal};
use super::proof::{engine_from_proof, EngineProof, FileProof, Manifest, MAX_MANIFEST};
use crate::fsutil::dirfd::DirFd;
use crate::pocket_media_worker::seal::SealError;
use crate::pocket_media_worker::{run_worker_entry, seal_file_to_memfd, seal_proof_memfd, EngineProofRef, Role, SealedMemfd, Start};
use crate::signed_data::PUBLIC_KEY;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

pub const MANIFEST_FILE: &str = "manifest.json";
pub const SIGNATURE_FILE: &str = "manifest.sig";

/// The short clip every version brings along to prove itself with.
const CLIP_FILE: &str = "selftest.mkv";

/// The name of the program's copy in memory. `pidof pocket-core` also looks at the program file, so under its own name the
/// copy would pass for a running game.
const PROGRAM_NAME: &std::ffi::CStr = c"pocket-media";

/// Why there is no engine.
#[derive(Debug)]
pub enum NoStart {
    /// The add-on's files can't be read.
    Card(io::Error),
    /// The manifest isn't signed by us, or breaks a rule.
    Manifest(Invalid),
    /// This version is blocked, or whether it is can't be told.
    Channel(Refusal),
    /// Made for another app version, interface or system.
    Unfit(Unfit),
    /// This file is not the one that was signed.
    File(&'static str, SealError),
    /// The player program couldn't be taken into memory.
    Program(io::Error),
}

/// An add-on's engine, ready for any number of workers. Everything in it is a sealed memory file.
pub struct Engine {
    engine: SealedMemfd,
    proof: SealedMemfd,
    clip: File,
    program: PathBuf,
    /// Keeps `program` alive, which names it by its descriptor.
    _program: OwnedFd,
    library_path: OsString,
}

impl Engine {
    /// A worker for `media`, a file opened for reading only.
    pub fn worker<'a>(&'a self, role: Role, media: &'a File) -> Start<'a> {
        Start { library_path: Some(&self.library_path), ..Start::new(role, &self.program, &self.engine, &self.proof, media) }
    }

    /// A worker for the add-on's own clip ([`crate::pocket_media_worker::run_selftest`]).
    pub fn self_test(&self) -> Start<'_> {
        self.worker(Role::SelfTest, &self.clip)
    }
}

/// Loads the version installed in `generation` for this app on this system. `program` is the installed pocket-core.
pub fn load(generation: &DirFd, program: &Path, known: &Known) -> Result<Engine, NoStart> {
    load_as(generation, program, known, &PUBLIC_KEY, crate::update::app_version(), this_host())
}

/// [`load`] for a test, which signs with a key of its own and says which app version and system it stands for. That only
/// counts here: the worker checks signature and version itself, and pocket-core's knows no key but ours.
#[doc(hidden)]
pub fn load_for_test(
    generation: &DirFd, program: &Path, known: &Known, key: &[u8; 32], app: &str, host: &str,
) -> Result<Engine, NoStart> {
    load_as(generation, program, known, key, app, host)
}

fn load_as(
    generation: &DirFd, program: &Path, known: &Known, key: &[u8; 32], app: &str, host: &str,
) -> Result<Engine, NoStart> {
    let read = |name: &str, most| generation.read_file_bounded(OsStr::new(name), most).map_err(NoStart::Card);
    let (raw, sig) = (read(MANIFEST_FILE, MAX_MANIFEST)?, read(SIGNATURE_FILE, MAX_SIG)?);
    let manifest = Manifest::read(&raw, &sig, key).map_err(NoStart::Manifest)?;
    known.may_start(&manifest.sha256).map_err(NoStart::Channel)?;
    manifest.needs.check(app, host).map_err(NoStart::Unfit)?;
    let clip = manifest.files.iter().find(|f| f.name == CLIP_FILE).expect("a manifest names every file of the package");
    let library_path = library_path(program).map_err(NoStart::Program)?;
    let copy = crate::showcase::program_in_memory(program, PROGRAM_NAME).map_err(NoStart::Program)?;
    Ok(Engine {
        engine: sealed(generation, manifest.engine())?,
        proof: seal_proof_memfd(&raw, &sig).map_err(|e| NoStart::File(MANIFEST_FILE, e))?,
        clip: for_reading(&sealed(generation, clip)?).map_err(|e| NoStart::File(CLIP_FILE, e.into()))?,
        program: format!("/proc/self/fd/{}", copy.as_raw_fd()).into(),
        _program: copy,
        library_path,
    })
}

/// This system's own name, by which Pocket Media is released (`app_media_linux`). Empty: one it isn't made for.
pub fn this_system() -> &'static str {
    if crate::device::baseos_host() {
        "baseos"
    } else if crate::paperplane::host() {
        "paperplane"
    } else if crate::device::darkos_port() {
        "darkos"
    } else if crate::card_host::here_or_own_brick() {
        // What is left of these is a TrimUI on pocket-ui's own card.
        "brick"
    } else if rocknix() {
        "rocknix"
    } else {
        ""
    }
}

/// ROCKNIX, pocket-ui's own image on it included. The cards' build never runs there.
fn rocknix() -> bool {
    static IS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !cfg!(feature = "brick") && *IS.get_or_init(|| names_rocknix(Path::new("/etc/os-release")))
}

fn names_rocknix(os_release: &Path) -> bool {
    std::fs::read_to_string(os_release).is_ok_and(|text| crate::update::os_release_field(&text, "OS_NAME").as_deref() == Some("ROCKNIX"))
}

/// The name `system` goes by in the add-on's signed documents ([`super::catalog::HOSTS`]).
///
/// PaperPlaneOS goes by BaseOS's name and dArkOS by the Brick's: versions of pocket-ui that are already out know only the
/// names in that list, and refuse a whole add-on list that holds another one.
pub fn package_host(system: &'static str) -> &'static str {
    match system {
        "paperplane" => "baseos",
        "darkos" => "brick",
        own => own,
    }
}

/// This system in a manifest's list of hosts. Empty is on none.
pub fn this_host() -> &'static str {
    package_host(this_system())
}

/// The player's program behind `bin`, the one games are started with: Pocket Media takes a copy of it.
///
/// PaperPlaneOS starts games through a script its start script writes, which runs `PAPERPLANE_PLAYER` with the shader
/// cache of games. The film's process and its worker are started with an environment of their own, where that script would
/// run nothing, and the libraries are beside the program it runs.
pub fn player_program(bin: &str) -> PathBuf {
    match std::env::var_os("PAPERPLANE_PLAYER").filter(|player| crate::paperplane::host() && !player.is_empty()) {
        Some(player) => player.into(),
        None => bin.into(),
    }
}

fn sealed(generation: &DirFd, signed: &FileProof) -> Result<SealedMemfd, NoStart> {
    let (file, _) = generation.open_file_read(OsStr::new(signed.name)).map_err(NoStart::Card)?;
    seal_file_to_memfd(&file, signed.size, &signed.sha256).map_err(|e| NoStart::File(signed.name, e))
}

/// The same memory file, opened anew without the right to write. A worker takes no other kind of media file.
fn for_reading(sealed: &SealedMemfd) -> io::Result<File> {
    File::open(format!("/proc/self/fd/{}", sealed.as_fd().as_raw_fd()))
}

/// Where the worker's program finds its libraries: beside itself on the card, then in the system. The same folders the
/// card's start script names (on a TrimUI its firmware's too), but never taken from the environment.
fn library_path(program: &Path) -> io::Result<OsString> {
    let app = program.parent().and_then(Path::parent).filter(|_| program.is_absolute());
    let path = app.map(|app| [app.as_os_str().as_bytes(), b"/lib"].concat());
    // The loader would read these as the end of a folder's name or as a placeholder.
    match path.filter(|p| !p.iter().any(|b| b":;$".contains(b))) {
        Some(mut path) => {
            if this_system() == "brick" {
                path.extend(b":/usr/trimui/lib");
            }
            path.extend(b":/usr/lib:/usr/lib/aarch64-linux-gnu");
            Ok(OsString::from_vec(path))
        }
        None => Err(io::ErrorKind::InvalidInput.into()),
    }
}

/// What the worker asks before it loads an engine: signature, target, interface and the oldest app version it works with.
pub fn vouch(manifest: &[u8], sig: &[u8], key: &[u8; 32]) -> Option<EngineProofRef> {
    let EngineProof { size, sha256, abi, target, version: _ } = engine_from_proof(manifest, sig, key).ok()?;
    Some(EngineProofRef { size, sha256, abi, target })
}

/// The whole life of `pocket-core --media-worker`. Takes nothing but engines signed by us.
pub fn run_worker() -> ! {
    run_worker_entry(|manifest, sig| vouch(manifest, sig, &PUBLIC_KEY))
}

#[cfg(all(test, not(feature = "brick")))]
mod rocknix_tests {
    use super::*;

    #[test]
    fn only_an_os_release_that_names_rocknix_is_rocknix() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("os-release");
        assert!(!names_rocknix(&file), "no file");
        for (text, is) in [
            ("OS_NAME=\"ROCKNIX\"\nHW_DEVICE=\"SM8250\"\nHW_ARCH=\"aarch64\"\n", true),
            ("NAME=\"ROCKNIX\"\nOS_NAME=ROCKNIX\n", true),
            ("NAME=\"Ubuntu\"\nID=ubuntu\n", false),
            ("OS_NAME=\"Knulli\"\nID_LIKE=\"ROCKNIX\"\n", false),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(names_rocknix(&file), is, "{text:?}");
        }
        assert_eq!(package_host("rocknix"), "rocknix");
        assert!(super::super::catalog::HOSTS.contains(&"rocknix"), "Beta 1 knows the name");
    }
}

#[cfg(all(test, feature = "brick"))]
mod tests {
    use super::*;

    #[test]
    fn every_system_has_its_name_and_the_one_it_goes_by_in_the_package() {
        crate::paperplane::check_hosts(|h| {
            let want = match h {
                "paperplane" => ("paperplane", "baseos"),
                "baseos" => ("baseos", "baseos"),
                "darkos" => ("darkos", "brick"),
                "brick-card" => ("brick", "brick"),
                _ => ("", ""),
            };
            assert_eq!((this_system(), this_host()), want, "{h}");
        });
    }

    /// The TrimUI's start script names the firmware's folder; the film's process gets nothing from the environment.
    #[test]
    fn the_player_looks_for_libraries_where_the_card_s_start_script_does() {
        crate::paperplane::check_hosts(|h| {
            let trimui = if h == "brick-card" { ":/usr/trimui/lib" } else { "" };
            let want = format!("/card/app/lib{trimui}:/usr/lib:/usr/lib/aarch64-linux-gnu");
            assert_eq!(library_path(Path::new("/card/app/bin/pocket-core")).unwrap(), OsString::from(want), "{h}");
        });
    }
}
