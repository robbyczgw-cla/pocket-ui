//! Talking to the running game: RetroArch network commands and sway window focus.

use std::net::{Ipv4Addr, UdpSocket};
use std::num::NonZeroU64;
use std::process::Command;
use std::time::{Duration, Instant};

use crate::core_command::{Order, Quit};
use crate::exit_receipt::ReceiptFor;
use crate::fast_switch::PocketCoreGroup;
use crate::quit::Signal;

pub const RETROARCH_APP_ID: &str = "com.libretro.RetroArch";
pub const OWN_APP_ID: &str = "pocket-ui";
/// pocket-ui's window on a two-screen handheld's lower screen (`second_screen`). Not a game: the rules below that
/// catch "every window but pocket-ui" leave it alone.
pub const SECOND_APP_ID: &str = "pocket-ui-second";
pub(crate) const RETROARCH_CMD_PORT: u16 = 55355;
/// Sends one RetroArch network command (e.g. "SAVE_STATE" or "LOAD_STATE") to localhost.
pub fn retroarch(cmd: &str) -> bool {
    retroarch_socket(RETROARCH_CMD_PORT).and_then(|s| s.send(cmd.as_bytes())).is_ok()
}

pub(crate) fn retroarch_socket(port: u16) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    socket.connect((Ipv4Addr::LOCALHOST, port))?;
    Ok(socket)
}

/// Ends RetroArch with SIGTERM: it quits cleanly and writes the auto state (BusyBox `pkill -x` does not
/// match it). While paused behind the quick menu RetroArch's loop sleeps and acts on neither SIGTERM nor
/// the QUIT command, so it gets focus (not fullscreen, the menu stays visible) and exits within ~250 ms.
pub fn quit_retroarch() -> bool {
    let sent = crate::proc::status_with_timeout(Command::new("pkill").args(["-TERM", "retroarch"]), SWAY_TIMEOUT).is_ok_and(|s| s.success());
    sent && swaymsg(&format!(r#"[app_id="{RETROARCH_APP_ID}"] focus"#))
}

/// pocket-core's command, by hand and without a number, for the pause menu's Quit with Settings > Continue where I quit off:
/// the battery save, no new auto-resume state. It ends the game only once that save is on the card.
pub const QUIT_WITHOUT_SAVING: &str = "quit nosave";

/// Asks the running pocket-core to end. The number is registered by the caller before this goes out, so an answer always
/// finds its question. False: it can't be reached; that says nothing about its saves and allows nothing.
pub fn ask_to_quit(kind: Quit, token: NonZeroU64) -> bool {
    pocket_core(&Order::line(kind, token))
}

/// Why a pocket-core game may be ended by a signal. Time that went by is no reason: each of these says who allowed it, for
/// one game and one order, and there is no other way to make one.
///
/// ```compile_fail,E0308
/// pocket_ui::control::terminate_game(1234, true);
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Consent {
    Player(DiscardConfirmed),
    Saved(ReceiptFor),
    Forced(ForcedEnd),
}

impl Consent {
    fn is_for(&self, group: &PocketCoreGroup) -> bool {
        match self {
            Consent::Player(c) => c.group == *group,
            Consent::Saved(r) => r.is_for(group),
            Consent::Forced(f) => f.group == *group,
        }
    }
}

/// The player chose "Quit without saving" for this game.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscardConfirmed {
    group: PocketCoreGroup,
    token: NonZeroU64,
}

impl DiscardConfirmed {
    /// Only where that row was chosen; `token` is the order it sends.
    pub fn by_player(group: &PocketCoreGroup, token: NonZeroU64) -> DiscardConfirmed {
        DiscardConfirmed { group: group.clone(), token }
    }

    pub fn token(&self) -> NonZeroU64 {
        self.token
    }
}

/// What can't wait for a game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emergency {
    EmptyBattery,
    Heat,
    /// The player was told that the game isn't saved, and switches the device off anyway.
    OffAnyway,
    /// The system ends pocket-ui itself.
    Sigterm,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForcedEnd {
    group: PocketCoreGroup,
    why: Emergency,
}

impl ForcedEnd {
    pub fn because(group: &PocketCoreGroup, why: Emergency) -> ForcedEnd {
        ForcedEnd { group: group.clone(), why }
    }
}

/// Sends a command line ("save 3", "load 3", "slot 3", "set <key> <value>", "reload", "quit") to the running pocket-core.
pub fn pocket_core(cmd: &str) -> bool {
    pocket_core_at(&core_pipe(), cmd)
}

/// The FIFO pocket-core reads; host test runs (`POCKET_CORE_TEST`) keep theirs in their own temporary folder.
pub fn core_pipe() -> std::path::PathBuf {
    if std::env::var_os("POCKET_CORE_TEST").is_some() { std::env::temp_dir().join("pocket-core.cmd") } else { "/tmp/pocket-core.cmd".into() }
}

/// [`pocket_core`] through the FIFO `pipe`.
pub fn pocket_core_at(pipe: &std::path::Path, cmd: &str) -> bool {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    // pocket-core holds the FIFO open for as long as it lives, even while frozen. Non-blocking, so
    // a FIFO left behind by a crashed pocket-core fails right away (ENXIO) instead of hanging the UI.
    std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(pipe)
        .and_then(|mut f| writeln!(f, "{cmd}"))
        .is_ok()
}

/// After a pocket-core game: asks `bin` to put back the CPU and fan settings that a killed pocket-core
/// left behind. Does nothing when there is nothing to undo.
pub fn restore_system(bin: &'static str) {
    restore_system_then(bin, || {});
}

/// `restore_system`, then `done` on the same thread once it has finished (or couldn't run): pocket-ui's fan outside
/// games waits for it, so it notes the system's trips and not what a killed game left (`perf_fan`).
pub fn restore_system_then(bin: &'static str, done: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let _ = Command::new(bin).arg("--restore-system").status();
        done();
    });
}

/// How long a `swaymsg` may take before the UI thread stops waiting for it (it answers in ~10 ms).
pub const SWAY_TIMEOUT: Duration = Duration::from_millis(1500);

/// Opening the pause menu waits for `get_tree`, `grim` and the focus change this long in all; a helper that
/// hangs costs the menu its background picture (or the window id), not a frozen UI. `get_tree` gets at most
/// `MENU_TREE`, and `MENU_SHOW` is kept back for the focus change.
pub const MENU_HELPERS: Duration = Duration::from_millis(400);
pub const MENU_TREE: Duration = Duration::from_millis(250);
pub const MENU_SHOW: Duration = Duration::from_millis(60);
/// How long the pause menu waits for pocket-core to say it has paused before it covers the game anyway
/// (`fast_switch::wait_paused`; it takes at most a frame, a 3D core's slow one included).
pub const MENU_PAUSE: Duration = Duration::from_millis(100);

fn swaymsg(cmd: &str) -> bool {
    swaymsg_within(cmd, SWAY_TIMEOUT)
}

/// One sway command (`output * power on`) through sway's IPC socket, `swaymsg` where there is none; within
/// `SWAY_TIMEOUT`. True when sway says it worked.
pub fn sway_command(cmd: &str) -> bool {
    swaymsg(cmd)
}

/// What our own screen bridge (`pocket-fb`) said to `bridge_quiet`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bridge {
    Done,
    /// Nobody listens on its socket: no bridge runs that could draw.
    Gone,
    /// It is there and didn't say that it does (busy, hanging, or a refusal).
    Silent,
}

/// Asks our own screen bridge (`pocket-fb`, `socket`) to finish the frame it is on and leave the screen alone (`quiet`), or
/// to draw again. A bridge that doesn't answer costs `timeout`, wherever it hangs.
pub fn bridge_quiet(socket: &std::path::Path, quiet: bool, timeout: Duration) -> Bridge {
    let cmd = if quiet { "pocket_quiet on" } else { "pocket_quiet off" };
    match ipc::request_at(socket, ipc::RUN_COMMAND, cmd, timeout) {
        Ok(r) if ipc::all_succeeded(&r) => Bridge::Done,
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => Bridge::Gone,
        _ => Bridge::Silent,
    }
}

fn swaymsg_within(cmd: &str, timeout: Duration) -> bool {
    match ipc::request(ipc::RUN_COMMAND, cmd, timeout) {
        Ok(reply) => ipc::all_succeeded(&reply),
        // No socket to talk to (not under sway, or `POCKETUI_SWAY_IPC=0`): the program, as before.
        Err(e) if ipc::unreachable(&e) => sway_ok(Command::new("swaymsg").arg(cmd), timeout),
        Err(_) => false,
    }
}

/// sway's IPC socket spoken directly (`SWAYSOCK`, which the launcher sets), instead of starting `swaymsg` for every
/// focus change: a process start, two pipe threads and the exit poll cost the UI thread 5 to 15 ms each time on the
/// device, more while a game tears down next to it; the socket answers in well under a millisecond. The protocol
/// is i3's: `i3-ipc`, payload length and message type as native-endian u32, the payload; the answer has the same
/// header and JSON. `POCKETUI_SWAY_IPC=0` goes back to `swaymsg` (to compare on the device).
/// `display_out` reads the outputs and listens to their events through it too.
pub mod ipc {
    use std::io::{self, Read, Write};
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    pub const RUN_COMMAND: u32 = 0;
    pub const GET_WORKSPACES: u32 = 1;
    pub const SUBSCRIBE: u32 = 2;
    pub const GET_OUTPUTS: u32 = 3;
    pub const GET_TREE: u32 = 4;
    pub const GET_VERSION: u32 = 7;
    /// An event's type has this bit set; `EVENT_OUTPUT` is an output appearing, going or changing.
    pub const EVENT_OUTPUT: u32 = 0x8000_0001;
    pub const MAGIC: &[u8; 6] = b"i3-ipc";

    /// `GET_TREE`'s JSON over sway's IPC socket, falling back to `swaymsg -t get_tree` only when there is no socket
    /// (`unreachable`). A slow socket returns `None` without a second try so the caller's timeout budget holds.
    pub fn tree_json(timeout: Duration) -> Option<String> {
        match request(GET_TREE, "", timeout) {
            Ok(tree) => Some(String::from_utf8_lossy(&tree).into_owned()),
            Err(e) if unreachable(&e) => {
                let out = crate::proc::run_with_timeout(std::process::Command::new("swaymsg").args(["-t", "get_tree"]), timeout).ok()?;
                out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
            }
            Err(_) => None,
        }
    }

    /// Sends one message and returns the answer's payload, all within `timeout`.
    pub fn request(kind: u32, payload: &str, timeout: Duration) -> io::Result<Vec<u8>> {
        let path = socket().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no SWAYSOCK"))?;
        request_at(&path, kind, payload, timeout)
    }

    pub fn socket() -> Option<std::path::PathBuf> {
        if std::env::var_os("POCKETUI_SWAY_IPC").is_some_and(|v| v == "0") {
            return None;
        }
        std::env::var_os("SWAYSOCK").filter(|p| !p.is_empty()).map(Into::into)
    }

    pub fn request_at(path: &std::path::Path, kind: u32, payload: &str, timeout: Duration) -> io::Result<Vec<u8>> {
        if timeout.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no time left"));
        }
        let deadline = Instant::now() + timeout;
        let mut s = connect_within(path, timeout)?;
        let left = || {
            let d = deadline.saturating_duration_since(Instant::now());
            if d.is_zero() {
                Err(io::Error::new(io::ErrorKind::TimedOut, "sway did not answer in time"))
            } else {
                Ok(d)
            }
        };
        s.set_write_timeout(Some(left()?))?;
        let mut msg = Vec::with_capacity(14 + payload.len());
        msg.extend_from_slice(MAGIC);
        msg.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
        msg.extend_from_slice(&kind.to_ne_bytes());
        msg.extend_from_slice(payload.as_bytes());
        s.write_all(&msg)?;
        let mut read_exact = |buf: &mut [u8]| -> io::Result<()> {
            let mut at = 0;
            while at < buf.len() {
                // macOS refuses the option (EINVAL) once the other side has closed; the read then returns at once.
                if let Err(e) = s.set_read_timeout(Some(left()?)) {
                    if e.kind() != io::ErrorKind::InvalidInput {
                        return Err(e);
                    }
                }
                match s.read(&mut buf[at..]) {
                    Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                    Ok(n) => at += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                        return Err(io::Error::new(io::ErrorKind::TimedOut, "sway did not answer in time"))
                    }
                    Err(e) => return Err(e),
                }
            }
            Ok(())
        };
        let mut head = [0u8; 14];
        read_exact(&mut head)?;
        let len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
        if &head[..6] != MAGIC || u32::from_ne_bytes(head[10..14].try_into().unwrap()) != kind || len > 64 << 20 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not an answer to our message"));
        }
        let mut body = vec![0u8; len];
        read_exact(&mut body)?;
        Ok(body)
    }

    /// `UnixStream::connect`, given up after `timeout`: with the other side's queue full (a screen bridge that hangs and accepts
    /// nobody) a plain connect waits for as long as that lasts. The kernel applies the send timeout to it.
    fn connect_within(path: &std::path::Path, timeout: Duration) -> io::Result<UnixStream> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;
        let name = path.as_os_str().as_bytes();
        // SAFETY: all-zero is a valid sockaddr_un.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if name.is_empty() || name.len() >= addr.sun_path.len() || name.contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a socket's path"));
        }
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (to, from) in addr.sun_path.iter_mut().zip(name) {
            *to = *from as libc::c_char;
        }
        // SAFETY: socket(2) hands out a new descriptor, owned here from its first moment.
        let fd = unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            OwnedFd::from_raw_fd(fd)
        };
        // SAFETY: fcntl(2) on our own descriptor.
        unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) };
        let s = UnixStream::from(fd);
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "nobody took the connection in time"));
            }
            s.set_write_timeout(Some(left))?;
            // SAFETY: `addr` is a filled-in sockaddr_un of that size.
            let rc = unsafe { libc::connect(s.as_raw_fd(), (&raw const addr).cast(), std::mem::size_of_val(&addr) as libc::socklen_t) };
            if rc == 0 {
                return Ok(s);
            }
            let e = io::Error::last_os_error();
            match e.kind() {
                io::ErrorKind::Interrupted => {}
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => std::thread::sleep(Duration::from_millis(1)),
                _ => return Err(e),
            }
        }
    }

    /// The socket isn't there to talk to (as opposed to sway being slow): worth trying `swaymsg` instead.
    pub fn unreachable(e: &io::Error) -> bool {
        matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused | io::ErrorKind::PermissionDenied)
    }

    /// The error in our own bridge's answer when it refuses only for the moment: it says nothing about the next time.
    pub const NOT_NOW: &str = "Not now.";

    /// `swaymsg`'s exit status for a RUN_COMMAND answer: every command of the line succeeded.
    pub fn all_succeeded(reply: &[u8]) -> bool {
        serde_json::from_slice::<Vec<serde_json::Value>>(reply).is_ok_and(|v| !v.is_empty() && v.iter().all(|r| r["success"].as_bool() == Some(true)))
    }
}

fn sway_ok(cmd: &mut Command, timeout: Duration) -> bool {
    crate::proc::run_with_timeout(cmd, timeout).is_ok_and(|o| o.status.success())
}

/// Makes every other window (the games) open fullscreen and focused. Some emulators, Dolphin's
/// nogui build among them, don't ask for fullscreen and would otherwise be tiled next to pocket-ui.
/// On a two-screen handheld DraStic is left out (`hostsys::spans_both_screens`): its window lies over both screens.
pub fn games_open_fullscreen() -> bool {
    let two = crate::device::current().model.is_some_and(|m| m.two_screens());
    swaymsg(&format!(r#"for_window [app_id="{}"] fullscreen enable, focus"#, fullscreen_app_pattern(crate::second_screen::offered(), two)))
        && swaymsg(r#"for_window [class=".*"] fullscreen enable, focus"#)
}

/// The windows the rule above makes fullscreen as they open: every game; with a second screen (`dual`) not pocket-ui's
/// window on it, and on a two-screen handheld (`two_screens`) not DraStic's.
fn fullscreen_app_pattern(dual: bool, two_screens: bool) -> String {
    if two_screens {
        format!("^(?!({OWN_APP_ID}|{OWN_APP_ID}-second|{})$).*", crate::hostsys::DRASTIC_APP_ID)
    } else {
        game_app_pattern(dual)
    }
}

/// The process group of the running game whose window lies over both screens (`hostsys::spans_both_screens`), 0 for
/// none: giving it the screen back after the menu focuses it and leaves its size alone (no `fullscreen enable`).
static BOTH_SCREENS: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// The game in process group `pgid` lies over both screens (`spawn_game`). pocket-ui leaves fullscreen, or its window
/// would hide the game's: sway draws no floating window over a fullscreen one. Alone on its screen, it still fills it.
pub fn game_on_both_screens(pgid: i32) {
    mark_both_screens(pgid);
    swaymsg(STEP_BACK);
}

/// pocket-ui's window stops being fullscreen; the game's comes in front.
const STEP_BACK: &str = if cfg!(feature = "brick") { r#"[app_id="pocket-ui"] fullscreen disable"# } else { r#"[app_id="^pocket-ui$"] fullscreen disable"# };

fn mark_both_screens(pgid: i32) {
    BOTH_SCREENS.store(pgid, std::sync::atomic::Ordering::SeqCst);
}

/// The game in `pgid` has ended (a later game's mark stays): pocket-ui is fullscreen again, as after any game.
pub fn game_off_both_screens(pgid: i32) {
    if unmark_both_screens(pgid) {
        swaymsg(&format!("{OWN_WINDOW} fullscreen enable"));
    }
}

fn unmark_both_screens(pgid: i32) -> bool {
    BOTH_SCREENS.compare_exchange(pgid, 0, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_ok()
}

fn on_both_screens() -> bool {
    BOTH_SCREENS.load(std::sync::atomic::Ordering::SeqCst) != 0
}

/// The `games_open_fullscreen` that `games_open_fullscreen_soon` started and nobody has waited for yet.
static RULES: std::sync::Mutex<Option<std::thread::JoinHandle<bool>>> = std::sync::Mutex::new(None);

/// `games_open_fullscreen` on a thread, so pocket-ui's first frame doesn't wait for two `swaymsg` (instant start).
/// A game must not open before the rules are in place: `launch` calls `rules_in_place` first.
pub fn games_open_fullscreen_soon() {
    let handle = std::thread::spawn(games_open_fullscreen);
    if let Ok(mut r) = RULES.lock() {
        *r = Some(handle);
    }
}

/// Waits for the rules `games_open_fullscreen_soon` is setting (at most two `swaymsg`, `SWAY_TIMEOUT` each).
/// Returns at once when they are set already or were never asked for.
pub fn rules_in_place() {
    let handle = RULES.lock().ok().and_then(|mut r| r.take());
    if let Some(h) = handle {
        let _ = h.join();
    }
}

/// pocket-ui's main window and no other. An `app_id` criterion is a regular expression in sway, where the plain name
/// takes the second screen's window (`SECOND_APP_ID`) along. `pocket-fb` compares names as they are, and one left
/// running from before an update knows the plain form only.
pub const OWN_WINDOW: &str = if cfg!(feature = "brick") { r#"[app_id="pocket-ui"]"# } else { r#"[app_id="^pocket-ui$"]"# };

/// Puts pocket-ui in front of the game. RetroArch pauses itself when it loses focus (pause_nonactive).
pub fn show_ui() -> bool {
    show_ui_within(SWAY_TIMEOUT)
}

pub fn show_ui_within(timeout: Duration) -> bool {
    swaymsg_within(&show_ui_cmd(), timeout)
}

/// Gives the screen and focus back to the game, which resumes by itself.
pub fn show_game() -> bool {
    swaymsg(&show_game_cmd(on_both_screens()))
}

/// Every window but pocket-ui: the game, whichever emulator it is (Wayland and XWayland). Used when the
/// game's window id is unknown, e.g. sway answered too slowly under load when the menu opened.
fn game_app_pattern(dual: bool) -> String {
    if dual { format!("^(?!{OWN_APP_ID}(-second)?$).*") } else { format!("^(?!{OWN_APP_ID}$).*") }
}

fn games() -> [String; 2] {
    [format!(r#"[app_id="{}"]"#, game_app_pattern(crate::second_screen::offered())), r#"[class=".*"]"#.to_string()]
}

fn show_ui_cmd() -> String {
    let [wayland, x] = games();
    format!(r#"{wayland} fullscreen disable; {x} fullscreen disable; {OWN_WINDOW} focus; {OWN_WINDOW} fullscreen enable"#)
}

/// `both_screens`: the game's window lies over both screens and only gets the focus back (`BOTH_SCREENS`).
fn show_game_cmd(both_screens: bool) -> String {
    let [wayland, x] = games();
    if both_screens {
        return format!(r#"{OWN_WINDOW} fullscreen disable; {wayland} focus"#);
    }
    format!(r#"{OWN_WINDOW} fullscreen disable; {wayland} focus; {wayland} fullscreen enable; {x} focus; {x} fullscreen enable"#)
}

/// Sway container id of the focused window, if it is not pocket-ui (the running game during play).
/// None as well when sway doesn't answer within `timeout`.
pub fn focused_window(timeout: Duration) -> Option<i64> {
    match ipc::request(ipc::GET_TREE, "", timeout) {
        Ok(tree) => focused_in(&tree),
        Err(e) if ipc::unreachable(&e) => focused_window_via(Command::new("swaymsg").args(["-t", "get_tree"]), timeout),
        Err(_) => None,
    }
}

fn focused_window_via(cmd: &mut Command, timeout: Duration) -> Option<i64> {
    let out = crate::proc::run_with_timeout(cmd, timeout).ok()?;
    focused_in(&out.stdout)
}

/// The focused window in sway's tree (`get_tree`'s JSON), if it is not pocket-ui.
fn focused_in(json: &[u8]) -> Option<i64> {
    let tree: serde_json::Value = serde_json::from_slice(json).ok()?;
    fn find(node: &serde_json::Value) -> Option<&serde_json::Value> {
        if node["focused"].as_bool() == Some(true) && matches!(node["type"].as_str(), Some("con" | "floating_con")) {
            return Some(node);
        }
        node["nodes"].as_array().into_iter().chain(node["floating_nodes"].as_array()).flatten().find_map(find)
    }
    let node = find(&tree)?;
    (node["app_id"].as_str() != Some(OWN_APP_ID)).then(|| node["id"].as_i64()).flatten()
}

/// The app id of the window of Pocket Media's film (`pocket_media_host::screen`).
pub const MEDIA_APP_ID: &str = "pocket-media";

/// How long until sway's windows are looked at again while a film has one.
const FILM_LOOK: Duration = Duration::from_millis(250);
/// So long a window is asked for in vain before it is let be: a sway that says nothing isn't asked for ever.
const FILM_GIVE_UP: Duration = Duration::from_secs(5);

/// Which window belongs in front while Pocket Media shows a film.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Front {
    Menu,
    Film,
}

/// Under sway the film's window and pocket-ui's are two full screens on top of each other. This keeps the right one
/// in front: pocket-ui's for a menu of its own and after the film, else the film's. It goes by what sway's tree
/// shows, not by what was asked before: a request can be turned down or answered too late, and the film's window
/// appears, and appears again, whenever its process gets that far.
#[derive(Default)]
pub struct FilmStack {
    /// A film has had a window since pocket-ui was last seen in front.
    owed: bool,
    /// `film` and `menu` at the last look, and when the same look is due again. None: given up.
    looked: Option<((bool, bool), Option<Instant>)>,
    /// Since when the wanted window hasn't been seen in front.
    missing: Option<Instant>,
}

impl FilmStack {
    /// `look` at the session's sway.
    pub fn settle(&mut self, film: bool, menu: bool) -> (bool, Option<Instant>) {
        self.look(Instant::now, film, menu, || ipc::tree_json(MENU_TREE), |cmd| {
            swaymsg(cmd);
        })
    }

    /// For after every event: `film` whether a film has a window or is about to, `menu` whether pocket-ui has a menu
    /// of its own up. `tree` is sway's `get_tree`, `run` sends it a command. Returns whether pocket-ui was asked to
    /// the front, and when to look again.
    fn look(&mut self, clock: impl Fn() -> Instant, film: bool, menu: bool, tree: impl FnOnce() -> Option<String>, run: impl FnOnce(&str)) -> (bool, Option<Instant>) {
        let now = clock();
        let want = match (film, menu) {
            (true, false) => Front::Film,
            (true, true) => Front::Menu,
            (false, _) if self.owed => Front::Menu,
            (false, _) => {
                (self.looked, self.missing) = (None, None);
                return (false, None);
            }
        };
        self.owed |= film;
        match self.looked {
            Some((last, due)) if last == (film, menu) => match due {
                None => return (false, None),
                Some(due) if now < due => return (false, Some(due)),
                Some(_) => {}
            },
            // Something else is wanted: asked for at once, with all its time.
            _ => self.missing = None,
        }
        let window = match want {
            Front::Menu => OWN_APP_ID,
            Front::Film => MEDIA_APP_ID,
        };
        let there = tree().and_then(|t| in_front(&t, window));
        if there == Some(false) {
            run(&match want {
                Front::Menu => show_ui_cmd(),
                // A film never lies over both screens.
                Front::Film => show_game_cmd(false),
            });
        }
        let raised = there == Some(false) && want == Front::Menu;
        match there {
            Some(true) if !film => {
                *self = FilmStack::default();
                return (false, None);
            }
            Some(true) => self.missing = None,
            // Behind, or sway doesn't say, or has no such window yet.
            _ => {
                if now.duration_since(*self.missing.get_or_insert(now)) >= FILM_GIVE_UP {
                    eprintln!("pocket media: sway doesn't show {window} in front, not asking any more");
                    (self.owed, self.looked, self.missing) = (false, Some(((film, menu), None)), None);
                    return (raised, None);
                }
            }
        }
        // Counted from here: an answer that took long doesn't make the next question due at once.
        let again = clock() + FILM_LOOK;
        self.looked = Some(((film, menu), Some(again)));
        (raised, Some(again))
    }
}

/// Whether the window of `app_id` has the focus and the full screen in sway's tree. None: the tree has no such window.
fn in_front(tree: &str, app_id: &str) -> Option<bool> {
    fn find(node: &serde_json::Value, app_id: &str, found: &mut Option<bool>) {
        if node["app_id"].as_str() == Some(app_id) {
            let there = node["focused"].as_bool() == Some(true) && node["fullscreen_mode"].as_i64().is_some_and(|m| m != 0);
            *found = Some(there || *found == Some(true));
        }
        for child in node["nodes"].as_array().into_iter().chain(node["floating_nodes"].as_array()).flatten() {
            find(child, app_id, found);
        }
    }
    let mut found = None;
    find(&serde_json::from_str(tree).ok()?, app_id, &mut found);
    found
}

/// Sends `sig` to the game's whole process group (pocket-ui starts every game in its own group).
fn signal_group(pgid: i32, sig: i32) -> bool {
    // SAFETY: kill(2) with a negative pid only signals that process group.
    if pgid <= 1 { return false; }
    let mut sent = unsafe { libc::kill(-pgid, sig) } == 0;
    #[cfg(target_os = "linux")]
    for pid in group_members(pgid) {
        // A port owns a session (setsid), and a mapper may change only its group.
        // Ordinary launches keep the original group scope; another session is never reached.
        if unsafe { libc::getpgid(pid) } != pgid {
            sent |= unsafe { libc::kill(pid, sig) } == 0;
        }
    }
    sent
}

/// Pauses every process of the running game; works for any emulator.
pub fn pause_game(pgid: i32) -> bool {
    signal_group(pgid, libc::SIGSTOP)
}

pub fn resume_game(pgid: i32) -> bool {
    signal_group(pgid, libc::SIGCONT)
}

/// Ends a pocket-core game that was asked to and doesn't, with the reason that allows it. False: not this game's reason, or
/// nobody is left.
pub fn terminate_game(group: &PocketCoreGroup, why: &Consent, sig: Signal) -> bool {
    if !why.is_for(group) || !group.is_there() {
        eprintln!("no {sig:?} to game {}: {why:?} isn't for it", group.pgid());
        return false;
    }
    end_group(group.pgid(), sig == Signal::Kill)
}

/// Last resort when an external emulator ignores the close request. pocket-core answers for its saves, so it is never ended by
/// a deadline ([`terminate_game`]).
pub fn terminate_emulator(pgid: i32, hard: bool) -> bool {
    if std::fs::read_to_string(format!("/proc/{pgid}/comm")).is_ok_and(|c| c.trim_end() == "pocket-core") {
        eprintln!("no signal to game {pgid}: it hasn't answered for its save");
        return false;
    }
    end_group(pgid, hard)
}

/// SIGTERM (`hard`: SIGKILL) to a game's processes, after a
/// SIGCONT in case it is frozen. A group led by ROCKNIX's runemu.sh keeps its leader: once its emulator has
/// ended, runemu.sh puts the CPU governor, GPU level and CPU cores back, which a signal to it would cut short.
fn end_group(pgid: i32, hard: bool) -> bool {
    resume_game(pgid);
    let sig = if hard { libc::SIGKILL } else { libc::SIGTERM };
    #[cfg(target_os = "linux")]
    {
        let spare = std::fs::read_to_string(format!("/proc/{pgid}/comm")).is_ok_and(|c| c.trim_end() == "runemu.sh");
        let mut sent = false;
        for pid in group_members(pgid).into_iter().filter(|p| !(spare && *p == pgid)) {
            // SAFETY: kill(2) on one process of the game's group.
            sent |= unsafe { libc::kill(pid, sig) } == 0;
        }
        sent
    }
    #[cfg(not(target_os = "linux"))]
    signal_group(pgid, sig)
}

/// Whether any live process of group `pgid` is left.
pub fn group_alive(pgid: i32) -> bool {
    #[cfg(target_os = "linux")]
    {
        !group_members(pgid).is_empty()
    }
    #[cfg(not(target_os = "linux"))]
    {
        // SAFETY: kill(2) with signal 0 only asks.
        pgid > 1 && unsafe { libc::kill(-pgid, 0) } == 0
    }
}

/// Live processes of the game group, or its private port session (whose id equals the leader's pid).
#[cfg(target_os = "linux")]
fn group_members(pgid: i32) -> Vec<i32> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(e.path().join("stat")).ok()?;
            // pid (comm) state ppid pgrp ...; comm may hold spaces and parentheses.
            let mut rest = stat.get(stat.rfind(')')? + 2..)?.split(' ');
            let state = rest.next()?;
            let group: i32 = rest.nth(1)?.parse().ok()?;
            let session: i32 = rest.next()?.parse().ok()?;
            ((group == pgid || session == pgid) && state != "Z" && state != "X").then_some(pid)
        })
        .collect()
}

/// Puts pocket-ui in front of the game window `con`.
pub fn show_ui_over(con: i64) -> bool {
    show_ui_over_within(con, SWAY_TIMEOUT)
}

pub fn show_ui_over_within(con: i64, timeout: Duration) -> bool {
    swaymsg_within(
        &format!(r#"[con_id={con}] fullscreen disable; {OWN_WINDOW} focus; {OWN_WINDOW} fullscreen enable"#),
        timeout,
    )
}

/// Gives the screen and focus back to the game window `con`.
pub fn show_window(con: i64) -> bool {
    swaymsg(&show_window_cmd(con, on_both_screens()))
}

/// `both_screens` as in `show_game_cmd`.
fn show_window_cmd(con: i64, both_screens: bool) -> String {
    if both_screens {
        return format!(r#"{OWN_WINDOW} fullscreen disable; [con_id={con}] focus"#);
    }
    format!(r#"{OWN_WINDOW} fullscreen disable; [con_id={con}] focus; [con_id={con}] fullscreen enable"#)
}

/// Asks the game window to close, as its own close button would; the emulator saves its config and exits.
/// It gets focus first (not fullscreen, the menu stays visible): paused clients like RetroArch only
/// act on the request while focused.
pub fn close_window(con: i64) -> bool {
    swaymsg(&format!("[con_id={con}] focus; [con_id={con}] kill"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    /// Without a window id (sway was slow to answer under game load) the menu and Continue must still
    /// move any game window, not only RetroArch: ARMSX2 stayed tiled next to pocket-ui after Continue.
    #[test]
    fn single_screen_game_rules_keep_their_original_scope() {
        assert_eq!(game_app_pattern(false), format!("^(?!{OWN_APP_ID}$).*"));
        assert_eq!(game_app_pattern(true), format!("^(?!{OWN_APP_ID}(-second)?$).*"));
        assert_eq!(fullscreen_app_pattern(false, false), game_app_pattern(false), "one screen: every game window as before");
    }

    /// RG DS Plus: ROCKNIX's menu plays a DS game on both screens, pocket-ui squeezed it onto the upper
    /// one, because its own rule made DraStic's window (sized over both outputs by libdrastouch) fullscreen on one output.
    #[test]
    fn on_two_screens_drastic_keeps_its_window_over_both() {
        let pattern = fullscreen_app_pattern(true, true);
        assert_eq!(pattern, format!("^(?!({OWN_APP_ID}|{OWN_APP_ID}-second|drastic)$).*"));
        // After the menu: the focus back, no fullscreen, with or without the window id.
        for cmd in [show_game_cmd(true), show_window_cmd(7, true)] {
            assert!(!cmd.contains("fullscreen enable") && cmd.contains("focus"), "{cmd}");
            assert!(cmd.starts_with(&format!("{OWN_WINDOW} fullscreen disable")), "pocket-ui steps back: {cmd}");
        }
        assert_eq!(show_window_cmd(7, false), format!(r#"{OWN_WINDOW} fullscreen disable; [con_id=7] focus; [con_id=7] fullscreen enable"#));
        // The mark belongs to its game: an old game's end leaves a newer one's.
        assert_eq!(STEP_BACK, format!("{OWN_WINDOW} fullscreen disable"), "pocket-ui stops covering it at the start");
        mark_both_screens(41);
        assert!(!unmark_both_screens(40));
        assert!(on_both_screens());
        assert!(unmark_both_screens(41));
        assert!(!on_both_screens());
    }

    #[test]
    fn without_a_window_id_any_game_window_is_shown_and_hidden() {
        for cmd in [show_ui_cmd(), show_game_cmd(false)] {
            assert!(cmd.contains(&format!(r#"[app_id="{}"]"#, game_app_pattern(crate::second_screen::offered()))), "any non-pocket-ui window: {cmd}");
            assert_eq!(format!("{OWN_APP_ID}-second"), SECOND_APP_ID, "the second screen's window is not a game");
            assert!(cmd.contains(r#"[class=".*"]"#), "XWayland games too: {cmd}");
        }
        assert!(show_game_cmd(false).contains("fullscreen enable") && show_game_cmd(false).starts_with(&format!("{OWN_WINDOW} fullscreen disable")));
        assert!(show_ui_cmd().ends_with(&format!("{OWN_WINDOW} fullscreen enable")));
        assert!(MENU_TREE >= Duration::from_millis(250), "get_tree under PS2 load took longer than 100 ms");
    }

    /// A stand-in for sway: pocket-ui's window, the film's when it opens, and the commands applied as sway reads
    /// them (an `app_id` without anchors matches any name it is part of).
    #[derive(Default)]
    struct Sway {
        /// (app id, focused, full screen, on the second screen)
        windows: Vec<(&'static str, bool, bool, bool)>,
        /// So many commands are turned down, so many trees don't come in time.
        refuses: u32,
        late: u32,
        /// So long a question takes.
        takes: Duration,
        asked: usize,
        ran: usize,
    }

    impl Sway {
        fn with_pocket_ui() -> std::cell::RefCell<Sway> {
            std::cell::RefCell::new(Sway { windows: vec![(OWN_APP_ID, true, true, false)], ..Sway::default() })
        }

        /// A new window, focused and full screen as `games_open_fullscreen`'s rule makes it.
        fn open(&mut self, app: &'static str) {
            for w in &mut self.windows {
                (w.1, w.2) = (false, w.2 && w.3);
            }
            self.windows.push((app, true, true, false));
        }

        /// The focus goes back to pocket-ui's window, which stays as small as the other one left it.
        fn close(&mut self, app: &str) {
            self.windows.retain(|w| w.0 != app);
            self.windows.iter_mut().filter(|w| w.0 == OWN_APP_ID).for_each(|w| w.1 = true);
        }

        fn front(&self) -> Option<&str> {
            self.windows.iter().find(|w| w.1 && w.2).map(|w| w.0)
        }

        fn tree(&mut self) -> Option<String> {
            self.asked += 1;
            if self.late > 0 {
                self.late -= 1;
                return None;
            }
            let nodes: Vec<_> = self.windows.iter().map(|w| serde_json::json!({"type": "con", "app_id": w.0, "focused": w.1, "fullscreen_mode": u8::from(w.2)})).collect();
            Some(serde_json::json!({"type": "root", "nodes": [{"type": "output", "nodes": nodes}]}).to_string())
        }

        fn run(&mut self, line: &str) {
            use crate::sway_ipc_server::{parse_command, split_actions, split_commands, Criteria};
            self.ran += 1;
            if self.refuses > 0 {
                self.refuses -= 1;
                return;
            }
            for command in split_commands(line) {
                let (criteria, actions) = parse_command(&command);
                let raw = criteria.expect("every command names its window");
                let want = raw.strip_prefix("app_id=").map(|w| w.trim_matches('"'));
                let hits: Vec<usize> = (0..self.windows.len())
                    .filter(|&i| match want {
                        Some(w) if !w.starts_with('^') => self.windows[i].0.contains(w),
                        _ => Criteria::parse(&raw).is_some_and(|c| c.matches(i as i64, None, Some(self.windows[i].0), None)),
                    })
                    .collect();
                for (i, action) in hits.iter().flat_map(|&i| split_actions(&actions).into_iter().map(move |a| (i, a))) {
                    match action.as_str() {
                        "focus" => self.windows.iter_mut().enumerate().for_each(|(n, w)| w.1 = n == i),
                        "fullscreen enable" => {
                            let second = self.windows[i].3;
                            self.windows.iter_mut().enumerate().filter(|(_, w)| w.3 == second).for_each(|(n, w)| w.2 = n == i);
                        }
                        "fullscreen disable" => self.windows[i].2 = false,
                        other => panic!("sway wasn't asked for this before: {other}"),
                    }
                }
            }
        }
    }

    fn look(stack: &mut FilmStack, sway: &std::cell::RefCell<Sway>, at: Instant, film: bool, menu: bool) -> (bool, Option<Instant>) {
        let clock = std::cell::Cell::new(at);
        let tree = || {
            let tree = sway.borrow_mut().tree();
            clock.set(clock.get() + sway.borrow().takes);
            tree
        };
        stack.look(|| clock.get(), film, menu, tree, |cmd| sway.borrow_mut().run(cmd))
    }

    /// A sway that says nothing is let be after about five seconds, and the next switch is asked for as any other.
    #[test]
    fn a_silent_sway_is_given_up_and_the_next_switch_works() {
        let (sway, mut stack, t) = (Sway::with_pocket_ui(), FilmStack::default(), Instant::now());
        sway.borrow_mut().open(MEDIA_APP_ID);
        look(&mut stack, &sway, t, true, false);
        let menu_at = t + Duration::from_secs(1);
        (sway.borrow_mut().late, sway.borrow_mut().takes) = (u32::MAX, MENU_TREE);
        let (mut at, before) = (menu_at, sway.borrow().asked);
        while let (_, Some(again)) = look(&mut stack, &sway, at, true, true) {
            assert_eq!(again, at + MENU_TREE + FILM_LOOK, "due after the answer didn't come, not at once");
            assert!(again < menu_at + FILM_GIVE_UP * 2, "still asking");
            at = again;
        }
        assert!(at >= menu_at + FILM_GIVE_UP && sway.borrow().asked - before > 5, "not given up early");
        let asked = sway.borrow().asked;
        assert_eq!(look(&mut stack, &sway, at + FILM_GIVE_UP, true, true), (false, None));
        assert_eq!(sway.borrow().asked, asked, "the same wish isn't asked for again");

        (sway.borrow_mut().late, sway.borrow_mut().takes) = (0, Duration::ZERO);
        let at = at + FILM_GIVE_UP * 2;
        look(&mut stack, &sway, at, true, false);
        assert!(look(&mut stack, &sway, at + FILM_LOOK, true, true).0);
        assert_eq!(sway.borrow().front(), Some(OWN_APP_ID));

        // Silent after the film as well: given up, and then nothing is owed.
        sway.borrow_mut().close(MEDIA_APP_ID);
        sway.borrow_mut().late = u32::MAX;
        let ended = at + FILM_LOOK * 2;
        let mut at = ended;
        while let (_, Some(again)) = look(&mut stack, &sway, at, false, false) {
            assert!(again < ended + FILM_GIVE_UP * 2, "still asking");
            at = again;
        }
        assert_eq!(look(&mut stack, &sway, at + FILM_GIVE_UP, false, true), (false, None));
    }

    /// A menu over a film, and the film after it: what sway turns down is asked for again, and only until it shows.
    #[test]
    fn a_switch_sway_refuses_is_asked_for_again_until_it_shows() {
        let (sway, mut stack, t) = (Sway::with_pocket_ui(), FilmStack::default(), Instant::now());
        sway.borrow_mut().open(MEDIA_APP_ID);
        assert_eq!(look(&mut stack, &sway, t, true, false), (false, Some(t + FILM_LOOK)));
        assert_eq!(sway.borrow().ran, 0, "the film is in front already");

        for (menu, front, start) in [(true, OWN_APP_ID, t), (false, MEDIA_APP_ID, t + FILM_LOOK * 8)] {
            let before = sway.borrow().ran;
            sway.borrow_mut().refuses = 2;
            // Wanted anew: asked at once, not when the next look is due.
            assert_eq!(look(&mut stack, &sway, start + Duration::from_millis(1), true, menu).0, menu);
            assert_eq!(look(&mut stack, &sway, start + Duration::from_millis(2), true, menu).0, false);
            assert_eq!(sway.borrow().ran, before + 1, "not asked at every event");
            assert_ne!(sway.borrow().front(), Some(front), "turned down");
            for n in 1..6 {
                look(&mut stack, &sway, start + FILM_LOOK * n + Duration::from_millis(1), true, menu);
            }
            assert_eq!(sway.borrow().front(), Some(front));
            assert_eq!(sway.borrow().ran, before + 3, "twice turned down, once done, then left alone");
        }
    }

    /// The film's window comes late, over a menu that is up by then; and so does the one of another process that goes
    /// on after sound that hung (`Do::Again`).
    #[test]
    fn a_film_window_that_appears_over_the_menu_is_put_behind_it_again() {
        let (sway, mut stack, t) = (Sway::with_pocket_ui(), FilmStack::default(), Instant::now());
        look(&mut stack, &sway, t, true, false);
        look(&mut stack, &sway, t + FILM_LOOK, true, false);
        assert_eq!((sway.borrow().ran, sway.borrow().front()), (0, Some(OWN_APP_ID)), "no window of the film yet, nothing to ask");
        look(&mut stack, &sway, t + FILM_LOOK * 2, true, true);
        assert_eq!(sway.borrow().ran, 0, "the menu is in front");

        for round in 1..3 {
            sway.borrow_mut().open(MEDIA_APP_ID);
            assert_eq!(sway.borrow().front(), Some(MEDIA_APP_ID));
            let (raised, again) = look(&mut stack, &sway, t + FILM_LOOK * (round * 4), true, true);
            assert!(raised && again.is_some(), "round {round}");
            assert_eq!(sway.borrow().front(), Some(OWN_APP_ID), "round {round}");
            sway.borrow_mut().close(MEDIA_APP_ID);
            look(&mut stack, &sway, t + FILM_LOOK * (round * 4 + 1), true, true);
        }
    }

    /// The film is over: pocket-ui takes the screen back, also when sway answers too late or says no at first, and
    /// then sway is left alone.
    #[test]
    fn after_the_film_pocket_ui_is_asked_for_until_it_is_back() {
        let (sway, mut stack, t) = (Sway::with_pocket_ui(), FilmStack::default(), Instant::now());
        assert_eq!(look(&mut stack, &sway, t, false, true), (false, None), "no film, no window to put anywhere");
        sway.borrow_mut().open(MEDIA_APP_ID);
        look(&mut stack, &sway, t, true, false);
        sway.borrow_mut().close(MEDIA_APP_ID);
        (sway.borrow_mut().late, sway.borrow_mut().refuses) = (2, 1);
        let mut at = t + FILM_LOOK;
        while let (_, Some(again)) = look(&mut stack, &sway, at, false, false) {
            assert!(at < t + FILM_LOOK * 10, "still asking");
            at = again;
        }
        assert_eq!(sway.borrow().front(), Some(OWN_APP_ID));
        assert_eq!(sway.borrow().ran, 2, "once turned down, once done");
        assert_eq!(look(&mut stack, &sway, at + FILM_LOOK, false, false), (false, None));
    }

    /// `[app_id="pocket-ui"]` is a regular expression to sway and took the second screen's window out of full screen.
    #[cfg(not(feature = "brick"))]
    #[test]
    fn a_command_for_pocket_uis_window_leaves_the_second_screens_alone() {
        let sway = Sway::with_pocket_ui();
        sway.borrow_mut().windows.push((SECOND_APP_ID, false, true, true));
        for cmd in [STEP_BACK.to_string(), show_window_cmd(7, false), show_window_cmd(7, true), format!("{OWN_WINDOW} focus; {OWN_WINDOW} fullscreen enable")] {
            sway.borrow_mut().run(&cmd.replace("[con_id=7]", r#"[app_id="^no-such-window$"]"#));
            assert_eq!(sway.borrow().windows[1], (SECOND_APP_ID, false, true, true), "{cmd}");
        }
        assert_eq!(sway.borrow().front(), Some(OWN_APP_ID));
    }

    #[test]
    fn a_swaymsg_that_hangs_costs_the_timeout_not_the_ui() {
        // The hung children note it when they get through their sleep: one of them getting there is what "the UI waited
        // for it" looks like, and it is an event, not a duration (the wall clock only says how loaded the machine is:
        // in a gate this took 2 s and more).
        let dir = TestDir::new("sway-hang");
        let marker = dir.join("finished");
        let hung = || sh(&format!("sleep 30; touch {}", marker.display()));
        assert!(!sway_ok(&mut hung(), Duration::from_millis(200)));
        assert!(focused_window_via(&mut hung(), Duration::from_millis(200)).is_none());
        assert!(!marker.exists(), "a hung swaymsg ran to its end: the UI waited for it");
    }

    #[test]
    fn a_spent_budget_does_not_even_start_swaymsg() {
        let dir = TestDir::new("spent-budget");
        let marker = dir.join("marker");
        // This thread's own CPU time, not the clock: a spent budget is over before anything is forked, so it costs
        // nothing at all. The wall clock measured the machine's load instead (over 100 ms in a gate).
        let cpu0 = crate::run_ahead::thread_cpu_ms();
        assert!(!sway_ok(&mut sh(&format!("touch {}", marker.display())), Duration::ZERO));
        let cpu = crate::run_ahead::thread_cpu_ms() - cpu0;
        assert!(!marker.exists(), "the program was started");
        assert!(cpu < 5.0, "{cpu:.2} ms of this thread's CPU for a spent budget");
    }

    /// A stand-in for sway's socket: answers each message with `reply` (or not at all), and hands back what it got.
    fn fake_sway(reply: Option<&'static str>) -> (tempfile::TempDir, std::path::PathBuf, std::thread::JoinHandle<Vec<u8>>) {
        use std::io::{Read, Write};
        // /tmp, not the temp dir: a socket path has room for about 100 bytes (macOS temp dirs are long).
        // The folder (and the socket in it) goes when the test ends.
        let dir = tempfile::Builder::new().prefix("pui-sway-").tempdir_in("/tmp").unwrap();
        let path = dir.path().join("s.sock");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut head = [0u8; 14];
            c.read_exact(&mut head).unwrap();
            let len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
            let mut got = head.to_vec();
            let mut body = vec![0u8; len];
            c.read_exact(&mut body).unwrap();
            got.extend_from_slice(&body);
            match reply {
                Some(r) => {
                    let mut out = b"i3-ipc".to_vec();
                    out.extend_from_slice(&(r.len() as u32).to_ne_bytes());
                    out.extend_from_slice(&head[10..14]);
                    out.extend_from_slice(r.as_bytes());
                    c.write_all(&out).unwrap();
                }
                None => std::thread::sleep(Duration::from_millis(600)),
            }
            got
        });
        (dir, path, server)
    }

    #[test]
    fn commands_go_over_sways_socket_in_its_own_format() {
        let (_dir, path, server) = fake_sway(Some(r#"[{"success":true},{"success":true}]"#));
        let reply = ipc::request_at(&path, ipc::RUN_COMMAND, "[con_id=7] focus; [con_id=7] kill", Duration::from_secs(5)).unwrap();
        assert!(ipc::all_succeeded(&reply));
        let got = server.join().unwrap();
        assert_eq!(&got[..6], b"i3-ipc");
        assert_eq!(u32::from_ne_bytes(got[6..10].try_into().unwrap()) as usize, got.len() - 14);
        assert_eq!(u32::from_ne_bytes(got[10..14].try_into().unwrap()), ipc::RUN_COMMAND);
        assert_eq!(&got[14..], b"[con_id=7] focus; [con_id=7] kill");
        let _ = std::fs::remove_file(&path);
        // swaymsg's exit status: one failed command (a criteria that matched nothing) fails the line.
        assert!(!ipc::all_succeeded(br#"[{"success":true},{"success":false,"error":"No matching node."}]"#));
        assert!(!ipc::all_succeeded(b"[]") && !ipc::all_succeeded(b"garbage"));
    }

    #[test]
    fn the_tree_comes_over_the_socket_too() {
        let tree = r#"{"type":"root","nodes":[{"type":"con","focused":false,"id":3,"app_id":"pocket-ui"},
            {"type":"con","focused":true,"id":7,"app_id":"mgba"}],"floating_nodes":[]}"#;
        let (_dir, path, server) = fake_sway(Some(tree));
        let reply = ipc::request_at(&path, ipc::GET_TREE, "", Duration::from_secs(5)).unwrap();
        assert_eq!(focused_in(&reply), Some(7));
        assert_eq!(u32::from_ne_bytes(server.join().unwrap()[10..14].try_into().unwrap()), ipc::GET_TREE);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_sway_that_does_not_answer_costs_the_timeout_and_no_socket_means_swaymsg() {
        let (_dir, path, server) = fake_sway(None);
        // The kind is the event: the stand-in answers only after 600 ms, so a `TimedOut` from the 150 ms limit is the
        // deadline and nothing else (a wall clock here measured the load).
        let e = ipc::request_at(&path, ipc::RUN_COMMAND, "focus", Duration::from_millis(150)).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
        assert!(!ipc::unreachable(&e), "a slow sway is not asked twice");
        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
        let e = ipc::request_at(&path, ipc::RUN_COMMAND, "focus", Duration::from_millis(150)).unwrap_err();
        assert!(ipc::unreachable(&e), "{e:?}");
    }

    /// A screen bridge that hangs takes no connection: once its queue is full, a plain connect waits for as long as it hangs.
    #[test]
    #[cfg(target_os = "linux")]
    fn a_socket_nobody_accepts_on_costs_the_timeout_too() {
        let dir = crate::testutil::TestDir::new("full-queue");
        let path = dir.join("s");
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        // SAFETY: listen(2) again on our own socket, with the shortest queue.
        assert_eq!(unsafe { libc::listen(std::os::fd::AsRawFd::as_raw_fd(&listener), 0) }, 0);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _first = std::os::unix::net::UnixStream::connect(&path).unwrap();
            let _ = tx.send(bridge_quiet(&path, true, Duration::from_millis(150)));
        });
        assert_eq!(rx.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))), Ok(Bridge::Silent));
        drop(listener);
        assert_eq!(bridge_quiet(&dir.join("s"), true, Duration::from_secs(5)), Bridge::Gone);
    }

    #[test]
    fn swaymsg_answers_are_still_read() {
        assert!(sway_ok(&mut sh("exit 0"), Duration::from_secs(5)));
        assert!(!sway_ok(&mut sh("exit 1"), Duration::from_secs(5)));
        let tree = r#"{"type":"root","nodes":[{"type":"con","focused":false,"id":3,"app_id":"pocket-ui"},
            {"type":"con","focused":true,"id":7,"app_id":"mgba"}],"floating_nodes":[]}"#;
        assert_eq!(focused_window_via(&mut sh(&format!("cat <<'EOF'\n{tree}\nEOF")), Duration::from_secs(5)), Some(7));
    }
}

/// Where the launcher (deploy/run-pocket-ui.sh) finds the running game's process group, to stop it if
/// pocket-ui dies while it runs.
const GAME_FILE: &str = "/tmp/pocket-ui.game";

/// Tells the launcher which process group the running game has (`None`: no game any more).
pub fn note_game(pgid: Option<i32>) {
    let _ = match pgid {
        Some(g) => std::fs::write(GAME_FILE, g.to_string()),
        None => std::fs::remove_file(GAME_FILE),
    };
}

/// Makes the process `cmd` starts get SIGTERM when the thread that starts it ends, so a pocket-core never
/// outlives a pocket-ui that crashed. Spawn from the main thread: the kernel ties this to the thread.
#[cfg(target_os = "linux")]
pub fn die_with_parent(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: getpid and the closure's prctl and getppid are async-signal-safe.
    let parent = unsafe { libc::getpid() };
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may have died before the prctl: then there is nobody left to play for.
            if libc::getppid() != parent {
                libc::_exit(1);
            }
            Ok(())
        })
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::os::unix::process::ExitStatusExt;
    use std::time::{Duration, Instant};

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_child_ends_with_the_thread_that_started_it() {
        let mut child = std::thread::spawn(|| die_with_parent(Command::new("sleep").arg("30")).spawn().unwrap()).join().unwrap();
        let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(3));
        while Instant::now() < end {
            if let Some(status) = child.try_wait().unwrap() {
                assert_eq!(status.signal(), Some(libc::SIGTERM));
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        panic!("the child outlived the thread that started it");
    }

    /// A game as pocket-ui starts it: a script called `runemu.sh` in its own process group runs an
    /// "emulator" in the foreground and notes in `cleanup` that it got to clean up after it, like ROCKNIX's.
    /// `emulator`: the emulator's trap for SIGTERM.
    struct FakeGame {
        dir: crate::testutil::TestDir,
        child: std::process::Child,
        pgid: i32,
    }

    impl FakeGame {
        fn start(leader: &str, emulator_trap: &str) -> FakeGame {
            use std::os::unix::process::CommandExt;
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let dir = TestDir::new(&format!("game-{n}"));
            let d = dir.display();
            let script = format!(
                "#!/bin/sh\nsh -c 'trap \"{emulator_trap}\" TERM; touch {d}/up; while :; do sleep 0.05; done'\necho \"cleanup after exit $?\" >{d}/cleanup\n"
            );
            let path = dir.join(leader);
            crate::testutil::write_executable(&path, script);
            let child = Command::new(&path).process_group(0).spawn().unwrap();
            let pgid = child.id() as i32;
            let end = Instant::now() + crate::testutil::timeout(Duration::from_secs(3));
            while !dir.join("up").exists() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(dir.join("up").exists(), "the fake emulator didn't start");
            FakeGame { dir, child, pgid }
        }

        /// How the leader ended, if it did within `within`.
        fn wait(&mut self, within: Duration) -> Option<std::process::ExitStatus> {
            self.wait_unscaled(crate::testutil::timeout(within))
        }

        fn wait_unscaled(&mut self, within: Duration) -> Option<std::process::ExitStatus> {
            let end = Instant::now() + within;
            while Instant::now() < end {
                if let Some(status) = self.child.try_wait().unwrap() {
                    return Some(status);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            None
        }

        fn cleanup(&self) -> Option<String> {
            std::fs::read_to_string(self.dir.join("cleanup")).ok().map(|s| s.trim().to_string())
        }
    }

    impl Drop for FakeGame {
        fn drop(&mut self) {
            unsafe { libc::kill(-self.pgid, libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }

    #[test]
    fn quitting_a_frozen_game_spares_runemu_so_it_cleans_up() {
        let mut game = FakeGame::start("runemu.sh", "exit 0");
        assert!(pause_game(game.pgid));
        assert!(terminate_emulator(game.pgid, false));
        let status = game.wait(Duration::from_secs(5)).expect("the game didn't end");
        assert_eq!(status.signal(), None, "runemu.sh itself was signalled: {status:?}");
        assert_eq!(game.cleanup().as_deref(), Some("cleanup after exit 0"));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_sigkill_reaches_an_emulator_that_ignores_sigterm_but_not_runemu() {
        let mut game = FakeGame::start("runemu.sh", "");
        terminate_emulator(game.pgid, false);
        assert!(game.wait_unscaled(Duration::from_millis(500)).is_none(), "the emulator ignores SIGTERM");
        terminate_emulator(game.pgid, true);
        let status = game.wait(Duration::from_secs(5)).expect("the game didn't end");
        assert_eq!(status.signal(), None, "runemu.sh itself was killed: {status:?}");
        assert_eq!(game.cleanup().as_deref(), Some("cleanup after exit 137"));
    }

    /// pocket-core leads its own group. No deadline ends it, only a reason of its own does.
    #[test]
    fn a_pocket_core_game_is_ended_only_for_a_reason_of_its_own() {
        let mut game = FakeGame::start("pocket-core", "exit 0");
        let other = FakeGame::start("pocket-core", "exit 0");
        let (group, others) = (PocketCoreGroup::of(game.pgid).unwrap(), PocketCoreGroup::of(other.pgid).unwrap());
        let token = crate::exit_receipt::new_token();
        assert!(!terminate_emulator(game.pgid, false) && !terminate_emulator(game.pgid, true));
        for foreign in [Consent::Player(DiscardConfirmed::by_player(&others, token)), Consent::Forced(ForcedEnd::because(&others, Emergency::EmptyBattery))] {
            assert!(!terminate_game(&group, &foreign, Signal::Kill), "{foreign:?}");
        }
        assert_eq!(game.wait(Duration::from_millis(300)), None, "signalled without a reason");
        assert!(terminate_game(&group, &Consent::Player(DiscardConfirmed::by_player(&group, token)), Signal::Term));
        let status = game.wait(Duration::from_secs(5)).expect("pocket-core didn't end");
        assert_eq!(status.signal(), Some(libc::SIGTERM));
        assert!(group_alive(other.pgid));
    }

    // This record belongs only to the mapper fixture, never to the game launch path.
    fn mapper_fixture_pid(path: &std::path::Path) -> Option<i32> {
        let record = std::fs::read_to_string(path).ok()?;
        record.strip_suffix('\n')?.parse().ok().filter(|pid| *pid > 1)
    }

    #[test]
    fn mapper_fixture_waits_until_its_pid_record_is_complete() {
        let dir = TestDir::new("mapper-record");
        let path = dir.join("helper");
        assert_eq!(mapper_fixture_pid(&path), None);
        for incomplete in ["", "1", "123", "bad\n", "0\n", "1\n", "-1\n", "99999999999999999999\n"] {
            std::fs::write(&path, incomplete).unwrap();
            assert_eq!(mapper_fixture_pid(&path), None, "not a complete mapper PID: {incomplete:?}");
        }
        let pid = std::process::id() as i32;
        std::fs::write(&path, format!("{pid}\n")).unwrap();
        assert_eq!(mapper_fixture_pid(&path), Some(pid));
    }

    #[test]
    fn a_ports_mapper_in_another_group_pauses_with_its_game() {
        use std::os::unix::process::CommandExt;
        struct Port { child: std::process::Child }
        impl Drop for Port {
            fn drop(&mut self) {
                // The unreaped child holds the session ID, also before the PID record is ready.
                signal_group(self.child.id() as i32, libc::SIGKILL);
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
        let dir = TestDir::new("port-pause-session");
        let mut cmd = Command::new("python3");
        cmd.args(["-c", "import os,time,sys\npid=os.fork()\nif pid == 0:\n os.setpgid(0,0)\n temporary=sys.argv[1] + '.new'\n with open(temporary, 'w') as record: record.write(str(os.getpid()) + '\\n')\n os.replace(temporary, sys.argv[1])\nwhile True: time.sleep(0.02)"])
            .arg(dir.join("helper"));
        // SAFETY: setsid is async-signal-safe, before exec.
        unsafe { cmd.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }); }
        let port = Port { child: cmd.spawn().unwrap() };
        let mut helper = None;
        crate::testutil::clock::wait_for(|| {
            helper = mapper_fixture_pid(&dir.join("helper"));
            helper.is_some()
        }, Duration::from_secs(3), "port mapper started");
        let helper = helper.unwrap();
        assert!(pause_game(port.child.id() as i32));
        let stopped = || std::fs::read_to_string(format!("/proc/{helper}/stat")).is_ok_and(|s| s.get(s.rfind(')').unwrap() + 2..).is_some_and(|r| r.starts_with("T ")));
        let end = Instant::now() + Duration::from_millis(500);
        while !stopped() && Instant::now() < end { std::thread::sleep(Duration::from_millis(5)); }
        assert!(stopped(), "the port's keyboard mapper must stop before the pause menu receives input");
        assert!(resume_game(port.child.id() as i32));
        crate::testutil::clock::wait_for(|| !stopped(), Duration::from_secs(2), "port mapper resumed");
    }
}
