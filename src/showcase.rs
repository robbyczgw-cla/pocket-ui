//! Showcase: the Cabinet's TV plays the real game. Resting about two
//! seconds on a game that was never played, the TV on the top board turns on and shows the game running: its title
//! screen, then the game's own demo, without sound. After [`LIVE`] it goes back to its still picture. Games already
//! played keep showing the player's last moment (`cabinet_tv::source`), as before.
//!
//! The game runs in a second pocket-core started with `--showcase` ([`headless`]): no window, no sound, no input, no
//! CPU or fan profile, an empty save folder of its own in /tmp (the player's saves are never read or written), and
//! `nice` 10, so the shelf always wins the CPU. It draws every second frame of a 60 Hz game (30 a second) through the
//! TV's CRT look at the glass's size and writes it to a frame file in /tmp ([`Writer`], [`Reader`]); the UI only
//! copies a finished screen into the TV.
//!
//! Only the small systems for now ([`SYSTEMS`]): the Game Boys, NES, SNES, Mega Drive.
//!
//! A on the playing TV goes on with that very game (step 2): pocket-ui asks the run to hand over (SIGUSR1), it writes
//! its state ([`hand_state`]) and the picture it stopped at ([`hand_frame`]) and ends; the picture grows out of the TV
//! to where the game will draw it, and pocket-core, held still until then (`startup::HOLD_PAUSE`), continues from the
//! state ([`STATE_ENV`], [`continue_from`]) with its sound fading in ([`FadeIn`]). Only for a game with nothing of its
//! own yet and no patch ([`untouched`]), on the core and from the very run that the TV played ([`Origin`]), and not sealed
//! in its film ([`usual_way`]); any other starts the usual way. Each of the three processes asks for itself, right before
//! what it does: pocket-ui before the signal and again before it starts the game, the run before it writes anything, the
//! game before its core sees a byte.
//!
//! The run is not a `pocket-core` to the system ([`PROCESS`], [`command`]): `pidof pocket-core` never sees it.

use std::fs::File;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::cabinet_art::Pic;
use crate::fsutil::log_line;

/// How long the player rests on a game before the TV turns on.
pub const DWELL: Duration = Duration::from_millis(2000);
/// How long the TV plays before it goes back to the still picture.
pub const LIVE: Duration = Duration::from_secs(25);
/// `LIVE`, or `POCKETUI_SHOWCASE_SECONDS` (measurements).
pub fn live() -> Duration {
    std::env::var("POCKETUI_SHOWCASE_SECONDS").ok().and_then(|s| s.parse().ok()).map_or(LIVE, Duration::from_secs)
}
/// Pictures a second on the TV.
pub const FPS: f64 = 30.0;
/// The systems whose games play on the TV: light cores only.
pub const SYSTEMS: &[&str] = &["gb", "gbc", "gba", "nes", "famicom", "snes", "sfc", "megadrive", "genesis", "mastersystem", "gamegear"];

const MAGIC: &[u8; 4] = b"PSHW";
const HEADER: u64 = 16;

/// Whether a system's games may play on the TV.
pub fn system_plays(system: &str) -> bool {
    SYSTEMS.contains(&system)
}

/// Whether the TV may play the game: Settings → Look → Cozy extras → "TV plays the game" (`Extra::TvPlaysGame`), **off
/// at the start**. Off, no player is ever started. `POCKETUI_SHOWCASE=1` / `=0` forces it for measurements and tools.
pub fn enabled() -> bool {
    match std::env::var("POCKETUI_SHOWCASE").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        // Android has no pocket-core to run (`cozy_extras::Extra::built`): a switch set before stays unread there.
        _ => crate::cozy_extras::Extra::TvPlaysGame.built() && crate::cozy_extras::on(crate::cozy_extras::Extra::TvPlaysGame),
    }
}

/// The frame file of the UI with this process id: in /tmp (RAM on the handhelds).
pub fn frame_file(ui_pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("pocket-showcase-{ui_pid}.frame"))
}

static NEXT_RUN_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Unique frame file for a single showcase run of `ui_pid` (in /tmp).
/// Because [`hand_state`] and [`hand_frame`] derive from this path, every demo run gets its own
/// isolated frame and handover files that never collide across rapid channel switches.
pub fn next_frame_file(ui_pid: u32) -> PathBuf {
    let run_id = NEXT_RUN_ID.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("pocket-showcase-{ui_pid}-{run_id}.frame"))
}

/// Sends `SIGUSR1` to a live showcase child to request state/frame handover.
/// Returns `false` if the child has already exited or `kill(SIGUSR1)` fails, so callers fall back
/// cleanly to a normal game start instead of hanging on a dead process.
pub fn signal_handover(child: &mut std::process::Child) -> bool {
    if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
        return false;
    }
    // SAFETY: `child` is an unreaped child owned by this process; checking `try_wait()` above avoids
    // signaling a reaped PID, and a non-zero return (e.g. ESRCH) triggers fallback to normal launch.
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGUSR1) == 0 }
}

/// The name the TV's player runs under: not `pocket-core`, so `pidof pocket-core` (BusyBox and procps match the name,
/// the first argument and the program file) and pocket-ui's own look at running games never take it for a game.
pub const PROCESS: &str = "pocket-showcase";

/// Holds the process id of whoever started the TV's player, for [`end_with_parent`].
const STARTER: &str = "POCKETUI_SHOWCASE_STARTER";

/// A command that runs `bin` (pocket-core) as [`PROCESS`], with the copy of the program it runs: kept until spawned.
pub struct Spawn {
    pub cmd: std::process::Command,
    _image: Option<std::os::fd::OwnedFd>,
}

/// The command for the TV's player: `bin` run from a copy in memory named [`PROCESS`], as `PROCESS` (BusyBox's and
/// procps' pidof look at the program file too, so a link or a new first argument alone wouldn't do). The copy lives as
/// long as the run (a few MB); where memory files are missing it runs `bin` itself.
pub fn command(bin: &Path) -> Spawn {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let image = program_in_memory(bin, c"pocket-showcase").ok();
    let mut cmd = match &image {
        Some(fd) => std::process::Command::new(format!("/proc/self/fd/{}", fd.as_raw_fd())),
        None => std::process::Command::new(bin),
    };
    cmd.arg0(PROCESS).env(STARTER, std::process::id().to_string());
    Spawn { cmd, _image: image }
}

/// The web demo has no memory files (and no pocket-core, so no showcase runs there).
#[cfg(not(any(target_os = "linux", target_os = "android")))]
pub fn program_in_memory(_bin: &Path, _name: &std::ffi::CStr) -> std::io::Result<std::os::fd::OwnedFd> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// `bin` copied into a memory file called `name`, sealed so that it stays what it is now. The descriptor can only read:
/// exec refuses a file still open for writing (ETXTBSY).
#[cfg(any(target_os = "linux", target_os = "android"))]
pub fn program_in_memory(bin: &Path, name: &std::ffi::CStr) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::io::Error;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::fs::OpenOptionsExt;
    const SEALS: libc::c_int = libc::F_SEAL_WRITE | libc::F_SEAL_SHRINK | libc::F_SEAL_GROW | libc::F_SEAL_SEAL;
    const MFD_EXEC: libc::c_uint = 0x10;
    let flags = libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING;
    let mut fd = crate::syscalls::memfd_create(name, flags | MFD_EXEC);
    // Kernels before 6.3 don't know the flag and let every memory file run.
    if fd < 0 && Error::last_os_error().raw_os_error() == Some(libc::EINVAL) {
        fd = crate::syscalls::memfd_create(name, flags);
    }
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: a new descriptor; the File takes ownership of it.
    let mut file = unsafe { File::from_raw_fd(fd) };
    std::io::copy(&mut File::open(bin)?, &mut file)?;
    // SAFETY: fcntl on a descriptor of this function's own.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, SEALS) } < 0 {
        return Err(Error::last_os_error());
    }
    let ro = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_CLOEXEC).open(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    // SAFETY: as above. A file that can't be sealed at all answers -1, which would have every bit set.
    let sealed = unsafe { libc::fcntl(ro.as_raw_fd(), libc::F_GET_SEALS) };
    if sealed < 0 || sealed & SEALS != SEALS {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    Ok(ro.into())
}

/// Which run plays what: the run itself (the name of its frame file), the game and its core, each with the file's identity
/// on the card. Fixed before the run starts, and only for a game that is [`untouched`]; what the run hands over carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin(String);

impl Origin {
    /// Of the run with the frame file `out` (or its `hand_state`), as everything is now. Err: why nobody may go on from it.
    pub fn of(data: &Path, out: &Path, system: &str, rom: &Path, core: &Path) -> Result<Origin, &'static str> {
        use std::os::unix::fs::MetadataExt;
        untouched(data, system, rom)?;
        let run = out.file_stem().ok_or(UNREADABLE)?;
        let file = |p: &Path| -> Result<String, &'static str> {
            let p = p.canonicalize().map_err(|_| UNREADABLE)?;
            let m = std::fs::metadata(&p).map_err(|_| UNREADABLE)?;
            Ok(format!("{p:?} {} {} {} {}.{}", m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec()))
        };
        Ok(Origin(format!("{run:?} {} {} {}", crate::region_pairs::own_system(system, rom), file(rom)?, file(core)?)))
    }
}

const UNREADABLE: &str = log_line("what lies beside it can't be read");

/// Why A on the playing TV starts the game the usual way (insertion scene, the film's tear) instead of going on with
/// the TV's run: None when it may go on. `began`: what the run was started as ([`Origin::of`]); `now`: the same question
/// for the game and the core that are about to start; `sealed`: it is still in the shop's film (Sealed new games), which
/// tears off at the first start and must never be skipped (Brick, 14.11.2026: Golden Sun went straight into its name entry).
pub fn usual_way(began: Option<&Origin>, now: &Result<Origin, &'static str>, sealed: bool) -> Option<&'static str> {
    match (began, now) {
        _ if sealed => Some(log_line("its film tears off first")),
        (_, Err(why)) => Some(why),
        (None, _) => Some(log_line("the TV began with a game that isn't new")),
        (Some(began), Ok(now)) if began != now => Some(log_line("the TV plays another game, core or run")),
        _ => None,
    }
}

/// Where the run stopped for A: its state (the game's memory), next to its frame file `out`.
pub fn hand_state(out: &Path) -> PathBuf {
    out.with_extension("state")
}

/// Where the run stopped for A: the game's own picture (not the TV's), next to its frame file `out`.
pub fn hand_frame(out: &Path) -> PathBuf {
    out.with_extension("last")
}

/// pocket-core: continue from this state file (the TV's run handed over), not from the game's own start.
pub const STATE_ENV: &str = "POCKET_CORE_SHOWCASE_STATE";
/// pocket-core: let the game's sound come up over this many ms instead of at once.
pub const FADE_IN_ENV: &str = "POCKET_CORE_FADE_IN_MS";
/// How long the sound takes to come up after the hand-over.
pub const FADE_IN: Duration = Duration::from_millis(500);
/// How long the picture takes to grow out of the TV.
pub const GROW: Duration = Duration::from_millis(360);

/// The folder pocket-core keeps a game's battery save in (as its `main`): next to the game, the Brick's own folder.
pub fn save_dir(system: &str, rom: &Path) -> PathBuf {
    #[cfg(feature = "brick")]
    if let Some(d) = std::env::var_os("POCKET_CORE_SAVE_DIR") {
        return PathBuf::from(d).join(system);
    }
    let _ = system;
    rom.parent().map_or_else(|| PathBuf::from("/storage/roms/misc"), Path::to_path_buf)
}

/// Whether the game is one that nobody has played yet, in any edition: no patch lies beside it or is chosen for it, and
/// there is no battery save, no moment and no unfinished write of one, its own or a patched edition's, whichever core's.
/// The run's state carries the game's memory, a save among it, so it must never stand in for one the player has. What
/// can't be read counts as there.
pub fn untouched(data: &Path, system: &str, rom: &Path) -> Result<(), &'static str> {
    const PATCH: &str = log_line("there is a patch for it");
    const SAVED: &str = log_line("it has a save of its own");
    let system = crate::region_pairs::own_system(system, rom);
    let (Some(stem), Some(beside)) = (rom.file_stem().and_then(|s| s.to_str()), rom.parent()) else { return Err(UNREADABLE) };
    let patches = beside.join(crate::softpatch::PATCHES_DIR);
    if [patches.join(stem), patches].iter().any(|dir| names_in(dir).is_none()) {
        return Err(UNREADABLE);
    }
    if !crate::softpatch::find_all(rom).is_empty() {
        return Err(PATCH);
    }
    match crate::softpatch::Edition::chosen(data, rom) {
        Ok(edition) if edition.files.is_empty() => {}
        Ok(_) => return Err(PATCH),
        Err(_) => return Err(log_line("the patch chosen for it isn't there")),
    }
    let dir = save_dir(system, rom);
    let save = |e: &&str| dir.join(format!("{stem}.{e}"));
    let on_the_way: Vec<String> = crate::game_files::SAVE_EXTS.iter().map(|e| crate::fsutil::way_prefix(&save(&e))).collect();
    let saves = names_in(&dir).ok_or(UNREADABLE)?;
    let is_save = |rest: &str| crate::game_files::SAVE_EXTS.contains(&rest.split('.').next().unwrap_or_default());
    if crate::game_files::SAVE_EXTS.iter().any(|e| save(e).exists())
        || saves.iter().any(|n| belongs(n, stem).is_some_and(is_save) || on_the_way.iter().any(|w| n.starts_with(&w.to_ascii_lowercase())))
    {
        return Err(SAVED);
    }
    // armGBA's moments sit apart (`armgba::state_base`): a moment there is the game's own too.
    let base = crate::slots::base_at(system, rom);
    let bases = if system == "psx" {
        vec![base.clone(), crate::frozen_phone::swanstation_state_base(&base, crate::frozen_phone::SWANSTATION_CORE)]
    } else {
        crate::armgba::bases(system, &base)
    };
    for base in bases {
        let (Some(dir), Some(name)) = (base.parent(), base.file_name().and_then(|n| n.to_str())) else { return Err(UNREADABLE) };
        // Every Continue a start would try, also one set aside after a crash (`slots::auto_candidates`), every slot, and
        // Earlier.
        let moments = names_in(dir).ok_or(UNREADABLE)?;
        if moments.iter().any(|n| belongs(n, name).is_some_and(|rest| rest.starts_with("pstate")))
            || crate::slots::auto_candidates(&crate::slots::auto_path(&base), true).iter().any(|p| p.exists())
            || !crate::timeline::entries(&base).is_empty()
        {
            return Err(SAVED);
        }
    }
    Ok(())
}

/// The names in `dir` in small letters (the cards' file systems don't tell the cases apart); none where there is no such
/// folder. None: it is there and can't be read.
fn names_in(dir: &Path) -> Option<Vec<String>> {
    match std::fs::read_dir(dir) {
        Ok(list) => list.map(|e| Some(e.ok()?.file_name().to_string_lossy().to_ascii_lowercase())).collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

/// What follows the game's name `stem` in a file `name` (of [`names_in`]) of the game or one of its patched editions, also
/// one that is hidden while it is written.
fn belongs<'a>(name: &'a str, stem: &str) -> Option<&'a str> {
    let stem = stem.to_ascii_lowercase();
    let name = name.strip_prefix('.').unwrap_or(name);
    let rest = name.strip_prefix(stem.as_str()).and_then(|r| r.strip_prefix('.'));
    let end = name.find(".patch-").map(|i| i + ".patch-".len() + 8);
    let edition = end.and_then(|end| Some((name.get(..end)?, name.get(end..)?))).filter(|(s, _)| crate::softpatch::is_patch_save_stem(s, &stem));
    edition.and_then(|(_, r)| r.strip_prefix('.')).or(rest)
}

/// Removes the files and folders of a run (its frame file, its hand-over, its save folder) that may or may not be
/// there: gone already is fine, anything else is said on stderr (a /tmp that can't be cleaned would fill the RAM).
pub fn clear(paths: &[&Path]) {
    for p in paths {
        let r = if p.is_dir() { std::fs::remove_dir_all(p) } else { std::fs::remove_file(p) };
        match r {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("showcase: {}: {e}", p.display()),
            _ => {}
        }
    }
}

/// What a run hands over is not wanted after all: removed once it is there, off the frame.
pub fn discard(state: PathBuf) {
    std::thread::spawn(move || {
        let t = Instant::now();
        while !state.exists() && t.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(20));
        }
        clear(&[&state]);
    });
}

/// pocket-core: the game goes on from the state that the TV's run handed over (`path`, waited for up to `wait`; it is gone
/// afterwards), if it is that run's and the game is still [`untouched`]. The caller holds the game's moments. Err: the game
/// is as it started, or its core says that it isn't and writes nothing any more (`Core::needs_fresh`).
pub fn continue_from(core: &mut crate::libretro::Core, data: &Path, system: &str, rom: &Path, core_so: &Path, path: &Path, wait: Duration) -> Result<(), String> {
    let t = Instant::now();
    while !path.exists() && t.elapsed() < wait {
        std::thread::sleep(Duration::from_millis(5));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()));
    clear(&[path]);
    let bytes = bytes?;
    let (from, state) = signed(&bytes, STATE_MAGIC).ok_or(log_line("not a run's state"))?;
    if Origin::of(data, path, system, rom, core_so)?.0.as_bytes() != from {
        return Err(log_line("another game's, core's or run's").into());
    }
    core.adopt(state)
}

const STATE_MAGIC: &[u8; 4] = b"PSHS";
const FRAME_MAGIC: &[u8; 4] = b"PSHL";

/// `what` with the run it is from in front.
fn sign(magic: &[u8; 4], origin: &Origin, what: &[u8]) -> Vec<u8> {
    let from = origin.0.as_bytes();
    [&magic[..], &(from.len() as u32).to_le_bytes(), from, what].concat()
}

/// The run and what it signed ([`sign`]).
fn signed<'a>(b: &'a [u8], magic: &[u8; 4]) -> Option<(&'a [u8], &'a [u8])> {
    let b = b.strip_prefix(magic)?;
    let len = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
    b[4..].split_at_checked(len)
}

/// Writes the hand-over: the state, then the picture (its file there means both are).
fn write_hand(out: &Path, origin: &Origin, state: &[u8], img: &crate::image::Image) -> std::io::Result<()> {
    let put = |to: PathBuf, bytes: &[u8]| -> std::io::Result<()> {
        let part = to.with_extension("part");
        std::fs::write(&part, bytes)?;
        std::fs::rename(&part, &to)
    };
    put(hand_state(out), &sign(STATE_MAGIC, origin, state))?;
    let mut b = Vec::with_capacity(8 + img.px.len() * 4);
    b.extend_from_slice(&img.w.to_le_bytes());
    b.extend_from_slice(&img.h.to_le_bytes());
    for p in &img.px {
        b.extend_from_slice(&p.to_le_bytes());
    }
    put(hand_frame(out), &sign(FRAME_MAGIC, origin, &b))
}

/// The picture the run `origin` stopped at (`hand_frame`), 0RGB.
pub fn read_hand_frame(path: &Path, origin: &Origin) -> Option<crate::image::Image> {
    let b = std::fs::read(path).ok()?;
    let (from, b) = signed(&b, FRAME_MAGIC)?;
    if from != origin.0.as_bytes() || b.len() < 8 {
        return None;
    }
    let w = u32::from_le_bytes(b[..4].try_into().ok()?);
    let h = u32::from_le_bytes(b[4..8].try_into().ok()?);
    if w == 0 || h == 0 || w > 4096 || h > 4096 || b.len() != 8 + (w * h * 4) as usize {
        return None;
    }
    let px = b[8..].chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    Some(crate::image::Image { w, h, px })
}

/// The sound coming up after a hand-over: silent at first, full after its length, no step on the way.
pub struct FadeIn {
    len: u32,
    done: u32,
    /// The level of what went out, per 50 ms block, from the first sample to 0.3 s past full (`report`).
    blocks: Vec<(f64, u32)>,
    block: u32,
    reported: bool,
}

/// No fade, nothing to report (a start that did not go on from the TV: pocket-core resets to this).
impl Default for FadeIn {
    fn default() -> FadeIn {
        FadeIn::new(0, 48000.0)
    }
}

impl FadeIn {
    /// Over `ms` at `rate` (frames a second); 0: no fade.
    pub fn new(ms: u32, rate: f64) -> FadeIn {
        let len = (ms as f64 * rate / 1000.0) as u32;
        FadeIn { len, done: 0, blocks: Vec::new(), block: (rate / 20.0).max(1.0) as u32, reported: len == 0 }
    }

    /// From pocket-core's `FADE_IN_ENV`.
    pub fn from_env(rate: f64) -> FadeIn {
        FadeIn::new(std::env::var(FADE_IN_ENV).ok().and_then(|v| v.parse().ok()).unwrap_or(0), rate)
    }

    /// Scales interleaved stereo `samples` on the way up.
    pub fn apply(&mut self, samples: &mut [i16]) {
        let watch = self.len + self.block * 6;
        if self.done >= watch {
            return;
        }
        for pair in samples.chunks_mut(2) {
            if self.done < self.len {
                let g = self.done as f32 / self.len as f32;
                // Smooth at both ends: no click where it starts, no corner where it is full.
                let g = g * g * (3.0 - 2.0 * g);
                for s in pair.iter_mut() {
                    *s = (*s as f32 * g) as i16;
                }
            }
            if self.done < watch {
                let i = (self.done / self.block) as usize;
                if self.blocks.len() <= i {
                    self.blocks.resize(i + 1, (0.0, 0));
                }
                let b = &mut self.blocks[i];
                b.0 += pair.iter().map(|s| (*s as f64) * (*s as f64)).sum::<f64>();
                b.1 += pair.len() as u32;
            }
            self.done = self.done.saturating_add(1);
        }
    }

    /// Once the sound is up and 0.3 s past: its level per 50 ms (dBFS, RMS) from the first sample, as measured in what
    /// went out (pocket-core prints it: the proof the sound came up softly and then stayed).
    pub fn report(&mut self) -> Option<String> {
        if self.reported || self.done < self.len + self.block * 6 {
            return None;
        }
        self.reported = true;
        let db: Vec<String> = self
            .blocks
            .iter()
            .map(|(sum, n)| {
                let rms = (sum / (*n).max(1) as f64).sqrt() / 32768.0;
                if rms > 0.0 { format!("{:.0}", 20.0 * rms.log10()) } else { "-inf".into() }
            })
            .collect();
        Some(format!("sound came up over {} ms, dBFS per 50 ms: {}", self.len as u64 * 1000 / (self.block as u64 * 20), db.join(" ")))
    }
}

/// The core file for a system's games, as pocket-ui would start them with pocket-core: the handheld cores, the routed
/// ones, the Brick's and the H700's own choices. None: no such core on this device.
pub fn core_for(system: &str, rom: &Path) -> Option<PathBuf> {
    let core = crate::hostsys::HANDHELD_CORES
        .iter()
        .find(|(s, _)| *s == system)
        .map(|(_, c)| *c)
        .or_else(|| crate::hostsys::find(system).map(|s| s.core))?;
    #[cfg(feature = "brick")]
    let core = crate::brick_profile::additional_core(system).unwrap_or_else(|| crate::brick_profile::core_for(core));
    // Game Boy Advance by who made the game's moments: gpSP on the H700, armGBA on the Brick (`h700_gba`), as a start.
    let core = if crate::h700_gba::is_gba(system) && crate::h700_gba::enabled() { crate::h700_gba::default_core(system, Some(rom)) } else { core };
    let path = crate::store::core_path(core);
    path.is_file().then_some(path)
}

/// Writes the screens of a showcase run: header (magic, sequence, width, height), then the pixels. The sequence is
/// written last, so a reader that sees it change after reading the pixels knows they were torn and waits a tick.
pub struct Writer {
    file: File,
    seq: u32,
    bytes: Vec<u8>,
}

impl Writer {
    pub fn create(path: &Path) -> std::io::Result<Writer> {
        let file = std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(true).open(path)?;
        file.write_all_at(MAGIC, 0)?;
        file.write_all_at(&0u32.to_le_bytes(), 4)?;
        Ok(Writer { file, seq: 0, bytes: Vec::new() })
    }

    pub fn write(&mut self, pic: &Pic) -> std::io::Result<()> {
        self.bytes.clear();
        self.bytes.reserve(pic.px.len() * 4);
        for p in &pic.px {
            self.bytes.extend_from_slice(&p.to_le_bytes());
        }
        // Odd while writing: a reader skips it.
        self.seq = self.seq.wrapping_add(1) | 1;
        self.file.write_all_at(&self.seq.to_le_bytes(), 4)?;
        let mut head = [0u8; 8];
        head[..4].copy_from_slice(&(pic.w as u32).to_le_bytes());
        head[4..].copy_from_slice(&(pic.h as u32).to_le_bytes());
        self.file.write_all_at(&head, 8)?;
        self.file.write_all_at(&self.bytes, HEADER)?;
        self.seq = self.seq.wrapping_add(1);
        self.file.write_all_at(&self.seq.to_le_bytes(), 4)
    }
}

/// Reads the newest screen of a showcase run (`Writer`).
pub struct Reader {
    path: PathBuf,
    file: Option<File>,
    seq: u32,
    bytes: Vec<u8>,
}

impl Reader {
    pub fn new(path: &Path) -> Reader {
        Reader { path: path.to_path_buf(), file: None, seq: 0, bytes: Vec::new() }
    }

    fn seq_now(&mut self) -> Option<u32> {
        if self.file.is_none() {
            self.file = File::open(&self.path).ok();
        }
        let f = self.file.as_ref()?;
        let mut head = [0u8; 8];
        f.read_exact_at(&mut head, 0).ok()?;
        (&head[..4] == MAGIC).then(|| u32::from_le_bytes([head[4], head[5], head[6], head[7]]))
    }

    /// A newer whole screen than the last one taken is there (cheap: 8 bytes).
    pub fn fresh(&mut self) -> bool {
        self.seq_now().is_some_and(|s| s != self.seq && s % 2 == 0 && s != 0)
    }

    /// The newest whole screen, if it is newer than the last one taken.
    pub fn take(&mut self) -> Option<Pic> {
        let seq = self.seq_now()?;
        if seq == self.seq || seq % 2 == 1 || seq == 0 {
            return None;
        }
        let f = self.file.as_ref()?;
        let mut head = [0u8; 8];
        f.read_exact_at(&mut head, 8).ok()?;
        let (w, h) = (u32::from_le_bytes([head[0], head[1], head[2], head[3]]), u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
        if w == 0 || h == 0 || w > 2048 || h > 2048 {
            return None;
        }
        self.bytes.resize((w * h * 4) as usize, 0);
        f.read_exact_at(&mut self.bytes, HEADER).ok()?;
        // Torn: the writer moved on while we read. The next tick takes the next one.
        if self.seq_now()? != seq {
            return None;
        }
        self.seq = seq;
        let mut pic = Pic::new(w as i32, h as i32, 0);
        for (p, b) in pic.px.iter_mut().zip(self.bytes.chunks_exact(4)) {
            *p = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        }
        Some(pic)
    }
}

/// A frame as 0RGB pixels, for the CRT look.
fn image_of(f: &crate::libretro::Frame) -> crate::image::Image {
    let rgb = f.to_rgb();
    crate::image::Image { w: f.width, h: f.height, px: rgb.chunks_exact(3).map(|c| (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32).collect() }
}

/// Mostly black: the boot of a game before its first picture (a few lit pixels of a logo count as black).
fn dark(img: &crate::image::Image) -> bool {
    let lit = img.px.iter().step_by(7).filter(|p| (**p >> 16 & 0xff) + (**p >> 8 & 0xff) + (**p & 0xff) > 60).count();
    lit * 7 < img.px.len() / 50
}

static TERM: AtomicBool = AtomicBool::new(false);
/// pocket-ui asked for the hand-over (SIGUSR1): A was pressed on the TV.
static HAND: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_: libc::c_int) {
    TERM.store(true, Ordering::Relaxed);
}

extern "C" fn on_hand(_: libc::c_int) {
    HAND.store(true, Ordering::Relaxed);
}

/// The layered core options pocket-core starts this game with: user `opt.*` over system options, device-tier defaults,
/// and matched game profile. The same layers keep handed-over save states compatible with the full session.
fn options_for(data: &Path, core_so: &Path, system: &str, rom: &Path) -> crate::core_options::OptionLayers {
    let settings = crate::options::GameSettings::load(data, system, rom);
    let saved = crate::core_options::saved_from(&settings.values);
    let core_id = crate::core_options::core_id(core_so);
    let mut recommended: Vec<(String, String)> = crate::hostsys::find(system)
        .map_or(&[][..], |h| h.options)
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let rom_id = crate::game_profiles::RomIdentity::from_path(system, rom, Some(data));
    let resolved = crate::game_profiles::resolve(system, &core_id, &rom_id, crate::device_tier::here(), crate::game_profiles::Capabilities::here());
    recommended.extend(resolved.tier_owned_pairs());
    crate::core_options::OptionLayers {
        underlay: Vec::new(),
        recommended,
        game_profile: resolved.game_owned_pairs(),
        saved,
    }
}

/// Gone with pocket-ui: SIGTERM once the process that started this one has ended, and the end itself two seconds later
/// where a core never looks. Not `PR_SET_PDEATHSIG`: the kernel ties that to the thread that started the process, and
/// pocket-ui starts the TV's player from one that ends right after.
#[cfg(target_os = "linux")]
fn end_with_parent() {
    // SAFETY: getppid, getpid, kill and _exit take no pointers.
    // As the starter named itself: by now it may be gone and this process somebody else's child.
    let parent = std::env::var(STARTER).ok().and_then(|p| p.parse().ok()).unwrap_or_else(|| unsafe { libc::getppid() });
    std::thread::spawn(move || {
        while unsafe { libc::getppid() } == parent {
            std::thread::sleep(Duration::from_millis(200));
        }
        unsafe { libc::kill(libc::getpid(), libc::SIGTERM) };
        std::thread::sleep(Duration::from_secs(2));
        unsafe { libc::_exit(0) };
    });
}

/// `pocket-core --showcase <core.so> <rom> --system S --out FILE --size WxH [--seconds N]`: plays the game without a
/// window or sound and writes its screens, through the TV's CRT look at WxH, to FILE ([`Writer`]). Prints what it cost
/// at the end (one line, `showcase-core …`). The exit code: 0 done, 1 the game didn't start, 2 wrong arguments.
pub fn headless(args: &[String]) -> i32 {
    let arg = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let (Some(core_so), Some(rom), Some(out), Some(size)) = (args.get(2).cloned(), args.get(3).cloned(), arg("--out"), arg("--size")) else {
        eprintln!("usage: pocket-core --showcase <core.so> <rom> --system S --out FILE --size WxH [--seconds N]");
        return 2;
    };
    let Some((w, h)) = size.split_once('x').and_then(|(w, h)| Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?))) else { return 2 };
    let seconds = arg("--seconds").and_then(|s| s.parse::<f64>().ok()).unwrap_or(live().as_secs_f64() + 2.0);
    let rom = PathBuf::from(rom);
    let system = arg("--system").unwrap_or_else(|| rom.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).unwrap_or("misc").to_string());
    unsafe {
        // Behind the shelf, always; quiet on TERM.
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        #[cfg(target_os = "linux")]
        libc::prctl(libc::PR_SET_NAME, c"pocket-showcase".as_ptr());
        libc::signal(libc::SIGTERM, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGUSR1, on_hand as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
    #[cfg(target_os = "linux")]
    end_with_parent();
    // An empty save folder of its own: the game starts fresh, and nothing of the player's is read or written.
    let saves = std::env::temp_dir().join(format!("pocket-showcase-{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&saves) {
        eprintln!("showcase: {}: {e}", saves.display());
        return 1;
    }
    let bios = crate::hostsys::bios_dir();
    let data = PathBuf::from(std::env::var("POCKETUI_DATA").unwrap_or_else(|_| "/storage/.config/pocket-ui".into()));
    let layers = options_for(&data, Path::new(&core_so), &system, &rom);
    // Before the core gets the game: what it plays from here on is this, whatever comes or goes on the card.
    let origin = Origin::of(&data, Path::new(&out), &system, &rom, Path::new(&core_so));
    let content = crate::hostsys::content_path(&system, &rom);
    let patches = if content.as_os_str().is_empty() { Vec::new() } else { crate::softpatch::find(&content) };
    let t0 = Instant::now();
    let core = match crate::libretro::Core::load_with_layers(Path::new(&core_so), &content, &bios, &saves, &layers, &patches) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("showcase: {e}");
            clear(&[&saves]);
            return 1;
        }
    };
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let mut writer = match Writer::create(Path::new(&out)) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("showcase: {out}: {e}");
            drop(core);
            clear(&[&saves]);
            return 1;
        }
    };
    let fps = if core.av.timing.fps > 1.0 { core.av.timing.fps } else { 60.0 };
    // Frames the core runs for each one shown: 2 at 60 Hz.
    let step = ((fps / FPS).round() as u32).max(1);
    let cpu = || crate::run_ahead::thread_cpu_ms();
    // The black boot, fast: at most four seconds of the game, as quick as the core goes.
    let skip_t = Instant::now();
    let mut skipped = 0u32;
    while skipped < (fps * 4.0) as u32 && !TERM.load(Ordering::Relaxed) {
        let (frame, ..) = core.run_with(0, if skipped % 4 == 3 { crate::libretro::AV_VIDEO } else { 0 });
        skipped += 1;
        if let Some(f) = frame {
            if !dark(&image_of(&f)) {
                break;
            }
        }
    }
    let skip_ms = skip_t.elapsed().as_secs_f64() * 1000.0;
    let started = Instant::now();
    let period = Duration::from_secs_f64(step as f64 / fps);
    let mut next = Instant::now();
    let (mut shown, mut late) = (0u32, 0u32);
    let (mut run_ms, mut look_ms) = (0.0f64, 0.0f64);
    let mut last: Option<crate::libretro::Frame> = None;
    let mut handed = false;
    while started.elapsed().as_secs_f64() < seconds && !TERM.load(Ordering::Relaxed) {
        // A on the TV: the game's memory and the picture it is at, for pocket-core to go on from (`continue_from`).
        // The picture is the one the TV shows: the state is taken after the frame it came from.
        if HAND.load(Ordering::Relaxed) {
            let now = Origin::of(&data, Path::new(&out), &system, &rom, Path::new(&core_so));
            match (&origin, usual_way(origin.as_ref().ok(), &now, false)) {
                (Ok(origin), None) if patches.is_empty() => {
                    if let (Some(f), Some(state)) = (&last, core.save_state()) {
                        handed = write_hand(Path::new(&out), origin, &state, &image_of(f)).is_ok();
                    }
                }
                (_, why) => eprintln!("showcase: not handed over: {}", why.unwrap_or("it plays with a patch")),
            }
            break;
        }
        let c0 = cpu();
        for i in 0..step {
            let (frame, ..) = core.run_with(0, if i + 1 == step { crate::libretro::AV_VIDEO } else { 0 });
            if let Some(f) = frame {
                last = Some(f);
            }
        }
        let c1 = cpu();
        run_ms += c1 - c0;
        if let Some(f) = &last {
            let pic = crate::cabinet_tv::crt(&image_of(f), w, h);
            if writer.write(&pic).is_err() {
                break;
            }
            shown += 1;
        }
        look_ms += cpu() - c1;
        next += period;
        let now = Instant::now();
        if next > now {
            // One nanosleep, which a signal ends early (std's sleep would go on): a hand-over doesn't wait for it.
            let d = next - now;
            let ts = libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as libc::c_long };
            unsafe { libc::nanosleep(&ts, std::ptr::null_mut()) };
        } else if now - next > period * 3 {
            // Far behind (the shelf took the CPU): go on from now rather than racing to catch up.
            late += 1;
            next = now;
        }
    }
    let secs = started.elapsed().as_secs_f64().max(0.001);
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let total_cpu_ms = (ru.ru_utime.tv_sec as f64 + ru.ru_stime.tv_sec as f64) * 1000.0 + (ru.ru_utime.tv_usec as f64 + ru.ru_stime.tv_usec as f64) / 1000.0;
    println!(
        "showcase-core system={system} handed={handed} fps={fps:.2} step={step} load_ms={load_ms:.0} skip_frames={skipped} skip_ms={skip_ms:.0} secs={secs:.1} shown={shown} shown_per_s={:.1} late={late} run_ms_per_shown={:.2} look_ms_per_shown={:.2} cpu_ms_total={total_cpu_ms:.0} max_rss_kb={}",
        shown as f64 / secs,
        run_ms / shown.max(1) as f64,
        look_ms / shown.max(1) as f64,
        ru.ru_maxrss
    );
    drop(core);
    clear(&[&saves, Path::new(&out)]);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_source_rule_showcase_frames() {
        let d = crate::testutil::TestDir::new("showcase-file-rule");
        let path = d.join("frame");
        let mut writer = Writer::create(&path).unwrap();
        writer.write(&Pic::new(3, 2, 0xff123456)).unwrap();
        let live = std::fs::read(&path).unwrap();
        drop(writer);
        let out = d.join("handover");
        let run = Origin("a run".into());
        write_hand(&out, &run, b"state", &crate::image::Image { w:3, h:2, px:vec![0x123456;6] }).unwrap();
        let hand = std::fs::read(hand_frame(&out)).unwrap();
        for (is_hand, seed) in [(false, live), (true, hand)] {
            for (label, bytes) in crate::file_faults::faults(&seed) {
                let _ = std::fs::remove_file(&path);
                if let Some(bytes) = bytes { std::fs::write(&path, bytes).unwrap(); }
                if is_hand {
                    let got = read_hand_frame(&path, &run);
                    if label == "valid" { let pic=got.unwrap(); assert_eq!((pic.w,pic.h,pic.px.len()),(3,2,6)); }
                } else {
                    let mut reader=Reader::new(&path); let got=reader.take();
                    if label == "valid" { let pic=got.unwrap();assert_eq!((pic.w,pic.h,pic.px.len()),(3,2,6)); }
                    assert!(reader.take().is_none(), "a live frame is not repeated");
                }
            }
        }
    }

    /// The TV plays the game only when the player switched it on (Settings → Look → Cozy extras): at the start no
    /// player is ever started (red before: `enabled()` was true unless `POCKETUI_SHOWCASE=0`).
    #[test]
    fn the_tv_does_not_play_the_game_at_the_start() {
        if std::env::var_os("POCKETUI_SHOWCASE").is_none() {
            assert!(!enabled());
        }
        assert!(!crate::cozy_extras::Extras::default().get(crate::cozy_extras::Extra::TvPlaysGame));
    }

    #[test]
    fn unique_run_frame_and_handover_paths_and_dead_child_handover_rejected() {
        let f1 = next_frame_file(std::process::id());
        let f2 = next_frame_file(std::process::id());
        assert_ne!(f1, f2, "consecutive showcase runs must use distinct frame paths");
        assert_ne!(hand_state(&f1), hand_state(&f2), "handover state paths must be unique per run");
        assert_ne!(hand_frame(&f1), hand_frame(&f2), "handover frame paths must be unique per run");

        // An already-exited child must fail signal_handover so callers fall back to a normal game launch.
        let mut dead = std::process::Command::new("/bin/true").spawn().expect("spawn true");
        let _ = dead.wait();
        assert!(!signal_handover(&mut dead), "dead showcase child must not accept SIGUSR1 handover");
    }

    #[test]
    fn a_screen_written_is_read_whole_once() {
        let d = crate::testutil::TestDir::new("showcase-frames");
        let path = d.join("f");
        let mut r = Reader::new(&path);
        assert!(r.take().is_none(), "no file yet");
        let mut w = Writer::create(&path).unwrap();
        assert!(!r.fresh() && r.take().is_none(), "nothing written yet");
        let mut pic = Pic::new(3, 2, 0xff112233);
        pic.px[5] = 0xffabcdef;
        w.write(&pic).unwrap();
        assert!(r.fresh());
        let got = r.take().unwrap();
        assert_eq!((got.w, got.h), (3, 2));
        assert_eq!(got.px, pic.px);
        assert!(!r.fresh() && r.take().is_none(), "the same screen is not taken twice");
        w.write(&Pic::new(4, 4, 0xff000000)).unwrap();
        assert_eq!(r.take().unwrap().w, 4);
    }

    /// What `pidof NAME` matches (BusyBox's `find_pid_by_name` and procps' pidof alike): the process name, the first
    /// argument's file name, or the program file's name.
    fn pidof_sees(pid: u32, name: &str) -> bool {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
        let argv0 = String::from_utf8_lossy(cmdline.split(|b| *b == 0).next().unwrap_or_default()).to_string();
        let exe = std::fs::read_link(format!("/proc/{pid}/exe")).map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let base = |s: &str| s.rsplit('/').next().unwrap_or_default().to_string();
        comm.trim() == name || base(&argv0) == name || base(&exe) == name
    }

    #[test]
    fn the_tv_player_is_never_taken_for_a_running_game() {
        // Step 1 (13.11.2026): the TV's player was a plain pocket-core, so `pidof pocket-core` (device-check, the
        // latency tools, other scripts) said "a game runs" for the 25 s the TV played.
        let d = crate::testutil::TestDir::new("showcase-name");
        let bin = d.join("pocket-core");
        std::fs::copy("/bin/sleep", &bin).unwrap();
        let mut spawn = command(&bin);
        spawn.cmd.arg("5");
        let mut child = spawn.cmd.spawn().unwrap();
        drop(spawn);
        let pid = child.id();
        let seen = pidof_sees(pid, "pocket-core");
        let real = std::process::Command::new("pidof").arg("pocket-core").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).to_string());
        let _ = child.kill();
        let _ = child.wait();
        assert!(!seen, "pidof pocket-core finds the TV's player");
        if let Some(out) = real {
            assert!(!out.split_whitespace().any(|p| p == pid.to_string()), "the real pidof finds it: {out}");
        }
    }

    #[test]
    fn a_game_with_a_save_of_its_own_never_goes_on_from_the_tv() {
        // The run's state carries the game's memory: going on from it, the next save would write the TV's fresh game
        // over the player's (a .srm brought from RetroArch, a .sav from another device).
        let d = crate::testutil::TestDir::new("showcase-saves");
        let rom = d.join("Showcase Saves Game.gba");
        std::fs::write(&rom, b"rom").unwrap();
        let data = d.join("data");
        let new = || untouched(&data, "gba", &rom).is_ok();
        assert!(new(), "nothing of its own: the TV's game goes on");
        // Another game whose name only begins the same, and the game's own picture, say nothing about it.
        for other in ["Showcase Saves Game 2.srm", "Showcase Saves.srm", "Showcase Saves Game.png", "Showcase Saves Game Deluxe.patch-0011aaff.srm"] {
            std::fs::write(d.join(other), b"other").unwrap();
        }
        assert!(new(), "another game's save is not this one's");
        for name in ["srm", "sav", "rtc", "SRM", "patch-0011aaff.srm", "patch-0011aaff.rtc", "srm.conflict"] {
            let save = d.join(format!("Showcase Saves Game.{name}"));
            std::fs::write(&save, b"save").unwrap();
            assert!(!new(), "{name}: it starts the usual way, with its save");
            std::fs::remove_file(&save).unwrap();
        }
        let unfinished = d.join(format!("{}next-none-0011aaff0011aaff", crate::fsutil::way_prefix(&d.join("Showcase Saves Game.srm"))));
        std::fs::write(&unfinished, b"save").unwrap();
        assert!(!new(), "a save whose write was cut off");
        std::fs::remove_file(&unfinished).unwrap();
        // A patch in each of its places, one chosen that isn't there, and a list of the choices that can't be read.
        for patch in ["Showcase Saves Game.ips", "patches/Showcase Saves Game.bps", "patches/Showcase Saves Game/Hard.ups"] {
            let patch = d.join(patch);
            std::fs::create_dir_all(patch.parent().unwrap()).unwrap();
            std::fs::write(&patch, b"PATCHEOF").unwrap();
            assert!(!new(), "{}", patch.display());
            std::fs::remove_file(&patch).unwrap();
        }
        assert!(crate::softpatch::set_selected_choice(&data, &rom, Some("Showcase Saves Game.ips")));
        assert!(!new(), "a patch was chosen for it");
        assert!(crate::softpatch::set_selected_choice(&data, &rom, None));
        assert!(new());
        std::fs::write(data.join("softpatches.json"), b"{").unwrap();
        assert!(!new(), "nobody knows what is chosen for it");
    }

    /// What was handed over goes on only as the very run, game and core it is from.
    #[test]
    fn a_hand_over_belongs_to_one_run_of_one_game_on_one_core() {
        let d = crate::testutil::TestDir::new("showcase-origin");
        let file = |name: &str| { let p = d.join(name); std::fs::write(&p, name).unwrap(); p };
        let (rom, core) = (file("Origin Game.gb"), file("a_libretro.so"));
        let of = |run: &str, rom: &Path, core: &Path| Origin::of(&d.join("data"), &d.join(run), "gb", rom, core);
        let run = of("run-1.frame", &rom, &core).unwrap();
        assert_eq!(usual_way(Some(&run), &of("run-1.state", &rom, &core), false), None, "its state is the run's");
        for (what, now) in [
            ("another run", of("run-2.frame", &rom, &core)),
            ("another game", of("run-1.frame", &file("Origin Other.gb"), &core)),
            ("another core", of("run-1.frame", &rom, &file("b_libretro.so"))),
            ("no core", of("run-1.frame", &rom, &d.join("gone_libretro.so"))),
        ] {
            assert!(usual_way(Some(&run), &now, false).is_some(), "{what}");
        }
        let save = file("Origin Game.srm");
        let now = of("run-1.frame", &rom, &core);
        assert!(now.is_err() && usual_way(Some(&run), &now, false).is_some(), "it has a save of its own by now");
        std::fs::remove_file(save).unwrap();
        // While the first one is still there: a freed file's number would go to the next one.
        std::fs::write(d.join("put here"), b"Origin Game.gb").unwrap();
        std::fs::rename(d.join("put here"), &rom).unwrap();
        assert!(usual_way(Some(&run), &of("run-1.frame", &rom, &core), false).is_some(), "another file under the game's name");
    }

    #[test]
    fn the_picture_a_run_stopped_at_is_read_back_whole() {
        let d = crate::testutil::TestDir::new("showcase-hand");
        let out = d.join("pocket-showcase-1.frame");
        let img = crate::image::Image { w: 3, h: 2, px: vec![1, 2, 3, 4, 5, 0xabcdef] };
        let run = Origin("a run".into());
        write_hand(&out, &run, b"state", &img).unwrap();
        let state = std::fs::read(hand_state(&out)).unwrap();
        assert_eq!(signed(&state, STATE_MAGIC), Some((&b"a run"[..], &b"state"[..])));
        for cut in 0..13 {
            assert_eq!(signed(&state[..cut], STATE_MAGIC), None, "{cut} bytes name no run");
        }
        assert!(read_hand_frame(&hand_frame(&out), &Origin("another run".into())).is_none(), "another run's picture");
        let back = read_hand_frame(&hand_frame(&out), &run).unwrap();
        assert_eq!((back.w, back.h, back.px), (3, 2, img.px));
        let whole = std::fs::read(hand_frame(&out)).unwrap();
        for cut in [0, 4, 8, 13, 17, 21, whole.len() - 1] {
            std::fs::write(hand_frame(&out), &whole[..cut]).unwrap();
            assert!(read_hand_frame(&hand_frame(&out), &run).is_none(), "a file cut at {cut} is no picture");
        }
    }

    #[test]
    fn the_sound_comes_up_softly_after_the_hand_over() {
        let mut fade = FadeIn::new(500, 48000.0);
        let mut first = vec![10000i16; 2 * 800];
        fade.apply(&mut first);
        assert!(first[0].abs() < 50, "no click where it starts: {}", first[0]);
        let steps: Vec<i32> = first.chunks(2).map(|p| p[0] as i32).collect();
        assert!(steps.windows(2).all(|w| w[1] >= w[0] && w[1] - w[0] < 100), "it rises without a step");
        let mut rest = vec![10000i16; 2 * 48000];
        fade.apply(&mut rest);
        // Frame d of the fade is rest[2 * (d - 800)]: still rising at 0.45 s (d 21600), full at 0.5 s (d 24000).
        assert!(rest[2 * 20800] < 9990 && rest[2 * 23200] == 10000, "full after 0.5 s, not before");
        let line = fade.report().expect("measured once it is up");
        let levels: Vec<f64> = line.rsplit(": ").next().unwrap().split(' ').map(|v| v.parse().unwrap_or(-200.0)).collect();
        assert!(levels[0] < levels[4] && levels[4] < levels[9] && levels[10] > -11.0, "rising, then full: {line}");
        assert!(fade.report().is_none(), "said once");
        // pocket-core resets to the default when a start does not go on from the TV (a game with a moment of its own):
        // the default has nothing to report, not a division by its zero block (Retroid pocket, 14.11.2026: "attempt to
        // divide by zero", Donkey Kong Country with a moment, the start failed).
        let mut reset = FadeIn::default();
        reset.apply(&mut [1000i16; 4800]);
        assert!(reset.report().is_none() && reset.report().is_none());
        let mut none = FadeIn::new(0, 48000.0);
        let mut s = vec![1234i16; 4];
        none.apply(&mut s);
        assert_eq!(s, vec![1234; 4], "no fade asked for: the sound as it is");
    }

    /// A game still sealed in its film never goes on from the TV: the first start is the tear scene (red before: the
    /// hand-over had no such condition and a never-played game, the only kind the TV plays, always went straight on).
    #[test]
    fn a_sealed_game_never_goes_on_from_the_tv() {
        let run = Origin("a run".into());
        assert_eq!(usual_way(Some(&run), &Ok(run.clone()), false), None, "an unsealed game with nothing of its own goes on");
        assert!(usual_way(Some(&run), &Ok(run.clone()), true).is_some(), "sealed: the usual start, with the tear");
        assert!(usual_way(None, &Ok(run.clone()), false).is_some(), "it had a save or a patch as the TV came on");
        assert_eq!(usual_way(Some(&run), &Err("a save"), false), Some("a save"), "one came since");
    }

    #[test]
    fn only_the_small_systems_play() {
        for s in ["gb", "gbc", "gba", "nes", "snes", "megadrive"] {
            assert!(system_plays(s), "{s}");
        }
        for s in ["psx", "n64", "psp", "dreamcast", "nds", "ports"] {
            assert!(!system_plays(s), "{s}");
        }
    }

    #[test]
    fn a_black_boot_is_dark_and_a_title_is_not() {
        let black = crate::image::Image { w: 160, h: 144, px: vec![0; 160 * 144] };
        assert!(dark(&black));
        let mut logo = black.clone();
        for p in logo.px.iter_mut().take(200) {
            *p = 0xffffff;
        }
        assert!(dark(&logo), "a small logo is still the boot");
        let title = crate::image::Image { w: 160, h: 144, px: (0..160 * 144).map(|i| if i % 3 == 0 { 0x8090a0 } else { 0x101010 }).collect() };
        assert!(!dark(&title));
    }
}
