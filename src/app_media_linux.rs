//! Pocket Media on Linux: the installed add-on behind the shared contract (`pocket_media::backend`).
//!
//! One [`Session`] per visit makes the small pictures and vouches for the player. Before every single start it asks the card anew
//! whether its version may still run. A film plays in a process of its own (`pocket_media_host::player`), whose window lies over the
//! app's: what the desk says goes there as well ([`show`]).

use pocket_ui::addons::channel::Refusal;
use pocket_ui::addons::install::{Checked, Fail, Here, Session, TRIAL};
use pocket_ui::addons::state::Trouble;
use pocket_ui::audio_route::{DisconnectWatch, RouteKind};
use pocket_ui::pocket_media::backend::{self, Action, Backend, Fault, Mode, Notify, Paths, Playback, Ports, Queue};
use pocket_ui::pocket_media::desk;
use pocket_ui::pocket_media::identity::Media;
use pocket_ui::pocket_media::local::Local;
use pocket_ui::pocket_media::pictures::{self, Ask, Picture, Source};
use pocket_ui::pocket_media_host::engine::Live;
use pocket_ui::pocket_media_host::player::{Bar, Gate, HostPlayer};
use pocket_ui::pocket_media_host::quiet;
use pocket_ui::pocket_media_host::wire::Shown;
use pocket_ui::pocket_media_worker::ipc::Frame;
use pocket_ui::pocket_media_worker::worker::{Error, MediaWorker};
use pocket_ui::pocket_media_worker::{Role, Start};
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{Duration, Instant};

/// The systems Pocket Media is released on, by their own names (`addons::loader::this_system`). On every other one only
/// the test switch shows it. The signed package has to name each one (`addons::loader::package_host`):
/// `tests/fixtures/addons/released-hosts.txt` holds those names for whoever makes the package.
const RELEASED: &[&str] = &["baseos", "brick", "paperplane", "rocknix"];

fn released_on(system: &str) -> bool {
    RELEASED.contains(&system)
}

/// A picture from here on into the film: far enough for more than a black start.
const PREVIEW_US: i64 = 60_000_000;
/// The rate the engine is opened with for a picture, which has no sound.
const RATE: u32 = 48_000;
/// Pictures being made end this fast before a film starts.
const PROBES_END: Duration = Duration::from_millis(500);

/// Before the app's window.
pub(crate) fn register() {
    let _ = backend::register(Arc::new(Addon));
}

struct Addon;

/// The player's program the add-on takes its copy of.
pub(crate) fn program() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| pocket_ui::addons::loader::player_program(super::host_bin()))
}

impl Backend for Addon {
    fn mode(&self) -> Mode {
        Mode::Addon
    }

    fn available(&self) -> bool {
        released_on(pocket_ui::addons::loader::this_system())
    }

    /// Installing is Settings → System → Add-ons; there is nothing to switch and no folder to choose.
    fn configure(&self, _: u64, _: Action, _: Notify) -> Result<(), Fault> {
        Err(Fault::Unavailable)
    }

    fn enter(&self, paths: Paths, _: &dyn Fn() -> bool) -> Result<Ports, Fault> {
        let session = Here::new(&paths.data, program()).start().map_err(fault)?;
        let headphones = Arc::new(DisconnectWatch::spawn(quiet::headphones_gone));
        *ears() = Arc::downgrade(&headphones);
        let visit = Arc::new(Visit { _headphones: headphones, session, data: paths.data, probes: Live::default(), confirmed: AtomicBool::default(), checking: Arc::default() });
        Ok(Ports { files: Arc::new(Local::new(&paths.es_systems)), source: visit.clone(), playback: Arc::new(Films(visit)) })
    }
}

/// What the add-on's refusal means to the player.
fn fault(why: Fail) -> Fault {
    eprintln!("pocket media: the add-on doesn't start: {why:?}");
    match why {
        Fail::NotInstalled => Fault::NotInstalled,
        Fail::Refused(Refusal::Blocked) => Fault::Blocked,
        Fail::Unfit(_) => Fault::Unavailable,
        Fail::Trouble(Trouble::Busy) | Fail::Stopped | Fail::NoSelfTest(_) => Fault::Busy,
        Fail::Card(_) => Fault::Unreadable,
        _ => Fault::Repair,
    }
}

/// The version whose engine ended, and the files it ended over, as long as the app runs.
fn ended() -> MutexGuard<'static, (String, Vec<(String, u64)>)> {
    static ENDED: Mutex<(String, Vec<(String, u64)>)> = Mutex::new((String::new(), Vec::new()));
    ENDED.lock().unwrap_or_else(|e| e.into_inner())
}

fn ended_over(version: &str, over: &Media) {
    let mut ended = ended();
    if ended.0 != version {
        *ended = (version.to_string(), Vec::new());
    }
    let file = (over.mark.clone(), over.size);
    if ended.1.len() < 2 && !ended.1.contains(&file) {
        ended.1.push(file);
    }
}

/// Whether this version's engine ended over two different files: one bad file alone says nothing about it.
pub(crate) fn died_twice(version: &str) -> bool {
    let ended = ended();
    ended.0 == version && ended.1.len() > 1
}

/// The add-on for one visit to the library.
struct Visit {
    /// Headphones that go away: the speaker never takes over by itself, and nothing that was opened for them starts on it.
    _headphones: Arc<DisconnectWatch>,
    session: Session,
    data: PathBuf,
    /// The workers that make a small picture now.
    probes: Live,
    /// This version has proven itself, or is being written down as good.
    confirmed: AtomicBool,
    /// The self test runs again after an engine died.
    checking: Arc<AtomicBool>,
}

impl Visit {
    /// No picture is made any more while a film starts: it needs the memory and the processor.
    fn end_probes(&self) {
        let until = Instant::now() + PROBES_END;
        while !self.probes.none() && Instant::now() < until {
            self.probes.kill();
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

struct Films(Arc<Visit>);

impl Playback for Films {
    fn player(&self, sid: u64, queue: Queue, notify: Notify) -> Result<Box<dyn desk::Player>, Fault> {
        let player = HostPlayer::new(self.0.clone(), self.0.data.clone(), sid, queue.kind, notify).map_err(|e| {
            eprintln!("pocket media: no player: {e}");
            Fault::Busy
        })?;
        *over() = Some((player.bar(), None));
        Ok(Box::new(Player(player)))
    }
}

/// The last silence there was, for a title that is wished for now ([`desk::Player::load_wished`]).
pub(crate) fn wish() -> u64 {
    quiet::last()
}

/// The last silence for headphones that went away.
pub(crate) fn headphones_gone() -> u64 {
    quiet::last_headphones_gone()
}

/// The visit's watch over the headphones.
fn ears() -> MutexGuard<'static, Weak<DisconnectWatch>> {
    static EARS: Mutex<Weak<DisconnectWatch>> = Mutex::new(Weak::new());
    EARS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where the sound goes, as that watch saw it last.
pub(crate) fn output() -> (RouteKind, String) {
    ears().upgrade().map_or((RouteKind::Unknown, String::new()), |watch| watch.output())
}

struct Player(HostPlayer);

impl desk::Player for Player {
    fn load(&mut self, load: desk::Load) -> io::Result<()> {
        self.0.load(load)
    }

    fn load_wished(&mut self, load: desk::Load, wish: u64) -> io::Result<()> {
        self.0.load_after(load, wish)
    }

    fn send(&mut self, command: desk::Command) {
        self.0.send(command);
    }

    fn state(&self) -> Option<desk::State> {
        self.0.state()
    }
}

impl Gate for Visit {
    fn start<'a>(&'a self, role: Role, media: &'a File) -> Result<Start<'a>, Fault> {
        self.end_probes();
        self.session.worker(role, media).map_err(fault)
    }

    fn version(&self) -> String {
        self.session.version().to_string()
    }

    /// The card is written on a thread of its own: the player's orders don't wait for it.
    fn played(self: Arc<Self>, time: Duration) {
        if time < TRIAL || self.confirmed.swap(true, Ordering::Relaxed) {
            return;
        }
        let _ = std::thread::Builder::new().name("media-confirm".into()).spawn(move || {
            if let Err(e) = Here::new(&self.data, program()).confirm(&self.session, time) {
                eprintln!("pocket media: this version isn't kept as a good one: {e:?}");
            }
        });
    }

    /// Was it the file or the add-on? Its own clip tells, on a thread that stays until then.
    fn died(&self, over: &Media) {
        eprintln!("pocket media: the engine ended over a file of {} bytes", over.size);
        ended_over(self.session.version(), over);
        if self.checking.swap(true, Ordering::Relaxed) {
            return;
        }
        let (data, checking) = (self.data.clone(), self.checking.clone());
        let started = std::thread::Builder::new().name("media-check".into()).spawn(move || {
            match Here::new(&data, program()).check_again() {
                Ok(Checked::Fine) => {}
                Ok(Checked::WentBack) => eprintln!("pocket media: the version before is active again"),
                Err(e) => eprintln!("pocket media: the add-on can't be checked: {e:?}"),
            }
            checking.store(false, Ordering::Relaxed);
        });
        if started.is_err() {
            self.checking.store(false, Ordering::Relaxed);
        }
    }
}

impl Source for Visit {
    fn engine(&self) -> String {
        self.session.version().to_string()
    }

    fn picture(&self, ask: Ask, stop: &dyn Fn() -> bool) -> io::Result<Option<Picture>> {
        let start = self.session.worker(Role::Probe, &ask.file.file).map_err(|e| io::Error::other(format!("{e:?}")))?;
        if stop() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut worker = MediaWorker::start(&start).map_err(|e| io::Error::other(format!("{e:?}")))?;
        let pid = worker.pid();
        self.probes.began(pid);
        let made = still(&mut worker, ask.poster, stop);
        self.probes.ends(pid);
        match made {
            // Ended here because a film starts: that says nothing about the file.
            _ if stop() => Err(io::ErrorKind::Interrupted.into()),
            Ok(picture) => Ok(picture),
            Err(e) => {
                eprintln!("pocket media: no picture of a file: {e:?}");
                Ok(None)
            }
        }
    }
}

/// The cover in the file, or a film's picture a little way in.
fn still(worker: &mut MediaWorker, poster: bool, stop: &dyn Fn() -> bool) -> Result<Option<Picture>, Error> {
    let refused = |e| if matches!(e, Error::Refused(_)) { Ok(None) } else { Err(e) };
    if let Err(e) = worker.open(RATE, 1) {
        return refused(e);
    }
    let info = worker.info()?;
    let at = if poster { 0 } else { info.dur_us.map_or(0, |d| (d / 10).clamp(0, PREVIEW_US)) };
    for at in [None, info.picture.is_some().then_some(at)] {
        if stop() {
            return Ok(None);
        }
        // Without a cover there is still the film; a song has only its cover.
        match worker.still(at, 0) {
            Ok(frame) => {
                let mut pixels = Vec::new();
                return Ok(worker.pictures().copy(&frame, &mut pixels).then(|| small(&frame, &pixels)).flatten());
            }
            Err(e) => refused(e).map(|_: Option<Picture>| ())?,
        }
        if at.is_none() && info.picture.is_none() {
            break;
        }
    }
    Ok(None)
}

/// As large as a card's picture may be, with square pixels, every one the mean of those it stands for.
fn small(frame: &Frame, pixels: &[u8]) -> Option<Picture> {
    let (fw, fh) = (u64::from(frame.w), u64::from(frame.h));
    let wide = (fw * u64::from(frame.sar.0.max(1)) / u64::from(frame.sar.1.max(1))).max(1);
    // Inside 320 by 320, and no more pixels than `MAX_PIXELS`.
    let scale = (320.0 / wide.max(fh) as f64).min((pictures::MAX_PIXELS as f64 / (wide * fh) as f64).sqrt()).min(1.0);
    let (w, h) = (((wide as f64 * scale) as u64).max(1), ((fh as f64 * scale) as u64).max(1));
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let (top, bottom) = (y * fh / h, ((y + 1) * fh / h).max(y * fh / h + 1));
        for x in 0..w {
            let (left, right) = (x * fw / w, ((x + 1) * fw / w).max(x * fw / w + 1));
            let (mut sum, mut n) = ([0u64; 3], 0);
            for line in top..bottom {
                for p in pixels.get((line * fw + left) as usize * 4..(line * fw + right) as usize * 4)?.chunks_exact(4) {
                    // Blue, green, red in memory.
                    (sum[0], sum[1], sum[2], n) = (sum[0] + u64::from(p[2]), sum[1] + u64::from(p[1]), sum[2] + u64::from(p[0]), n + 1);
                }
            }
            let [r, g, b] = sum.map(|s| (s / n) as u16);
            px.push(r >> 3 << 11 | g >> 2 << 5 | b >> 3);
        }
    }
    Picture::new(w as u16, h as u16, px)
}

/// The bar over the film that plays, and what it shows.
type Over = Option<(Bar, Option<Shown>)>;

fn over() -> MutexGuard<'static, Over> {
    static OVER: Mutex<Over> = Mutex::new(None);
    OVER.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the desk has to say goes over the film, whose window covers the desk. None: nothing.
pub(crate) fn show(desk: Option<Shown>) {
    if let Some((bar, shown)) = over().as_mut() {
        if *shown != desk {
            bar.show(desk.clone());
            *shown = desk;
        }
    }
}

/// The player is gone.
pub(crate) fn closed() {
    *over() = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_small_picture_keeps_the_shape_and_the_colours() {
        let frame = |w: u32, h: u32, sar| Frame { slot: 0, pts_us: 0, dur_us: 0, w, h, pitch: w * 4, sar, key: true };
        let red = |n: u32| [0u8, 0, 255, 0].repeat(n as usize);
        for (w, h, sar, want) in [(1280, 720, (1, 1), (320, 180)), (720, 576, (64, 45), (320, 180)), (500, 500, (1, 1), (240, 240)), (720, 1280, (1, 1), (180, 320)), (64, 64, (1, 1), (64, 64)), (1920, 2, (1, 1), (320, 1))] {
            let image = small(&frame(w, h, sar), &red(w * h)).unwrap().image();
            assert!(image.w.abs_diff(want.0) <= 1 && image.h.abs_diff(want.1) <= 1, "{w}x{h}: {}x{}", image.w, image.h);
            assert!(image.px.iter().all(|p| *p == 0xff_00_00), "{w}x{h}");
        }
        assert!(small(&frame(8, 8, (1, 1)), &red(63)).is_none(), "fewer pixels than it says");
    }

    /// "" is every system without a name of its own (`addons::loader::this_system`).
    #[test]
    fn only_released_systems_have_the_add_on() {
        for (system, there) in [("baseos", true), ("brick", true), ("paperplane", true), ("rocknix", true), ("", false), ("darkos", false)] {
            assert_eq!(released_on(system), there, "{system:?}");
        }
    }

    /// A released system whose name the package lacks would show an entry that can't be installed.
    #[test]
    fn whoever_makes_the_package_reads_every_name_it_needs() {
        use pocket_ui::addons::{catalog::HOSTS, loader::package_host};
        let needed: Vec<&str> = HOSTS.into_iter().filter(|h| RELEASED.iter().any(|s| package_host(s) == *h)).collect();
        assert!(RELEASED.iter().all(|s| needed.contains(&package_host(s))), "a released system goes by no name a package can have");
        assert_eq!(include_str!("../tests/fixtures/addons/released-hosts.txt").lines().collect::<Vec<_>>(), needed);
    }

    #[test]
    fn only_two_different_files_speak_against_a_version() {
        let film = |mark: &str| Media { kind: pocket_ui::pocket_media::identity::Kind::Video, root: String::new(), rel: "a.mkv".into(), size: 9, mtime: 0, mark: mark.into() };
        ended_over("new", &film("a"));
        ended_over("new", &film("a"));
        assert!(!died_twice("new"));
        ended_over("new", &film("b"));
        assert!(died_twice("new") && !died_twice("old"));
        ended_over("newer", &film("a"));
        assert!(!died_twice("new") && !died_twice("newer"));
    }
}
