//! PaperPlane's own Syncthing (`ppsync`) and Tailscale (`ppts`). The system starts each while its switch on GAMES is on and
//! Wi-Fi has a lease, and stops it before Wi-Fi goes, a sleep and a power off. pocket-ui turns the switch and keeps
//! Syncthing still while a game or a restore of older saves has the save files.
//!
//! Still means what the system's `netapps.sh` asks of a frontend: [`HELD`] names pocket-ui, so that nothing starts, and
//! SIGSTOP goes to the process group of a Syncthing that runs. A change from another device then waits. Afterwards Syncthing
//! sees that the file has changed here too, and keeps both versions.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub struct Service {
    helper: &'static str,
    /// The name of its process, as the kernel has it.
    comm: &'static str,
    programs: &'static [&'static str],
    run: &'static str,
    /// Its folder on GAMES, with the saved switch.
    games: &'static str,
}

pub static SYNCTHING: Service = Service {
    helper: "ppsync",
    comm: "syncthing",
    programs: &["usr/sbin/syncthing"],
    run: "run/ppsync",
    games: "mnt/games/PaperPlane/sync",
};
pub static TAILSCALE: Service = Service {
    helper: "ppts",
    comm: "tailscaled",
    programs: &["usr/sbin/tailscaled", "usr/sbin/tailscale"],
    run: "run/ppts",
    games: "mnt/games/PaperPlane/tailscale",
};

const HELD: &str = "run/ppnet/held";
/// Starts the system held back meanwhile.
const PENDING: &str = "run/ppnet/pending";
/// Why Syncthing stands still, for `game-end`: a game's end lets it go on, a restore that was cut short does not.
const REASON: &str = "run/pocket-ui/sync-held";
pub const SYNC_DID_NOT_START: &str = "Syncthing didn't start";
/// Makes Syncthing's configuration as its first start would (`first_config` of `ppsync`) and puts our login in it, all while
/// nothing listens. The password goes from its file to Syncthing's stdin. Fails unless the system's own login is gone.
const SYNC_LOGIN: &str = r#"
umask 077
PPSYNC_SOURCE_ONLY=1
. "$0" || exit 1
mkdir -p "$R" || exit 1
[ -s "$GAMES_DIR/config.xml" ] && [ -s "$GAMES_DIR/key.pem" ] || first_config || exit 1
pass=$(cat "$2") && [ -n "$pass" ] || exit 1
printf %s "$pass" | HOME=$R "$BIN" generate --config="$GAMES_DIR" --data="$DB" --gui-user="$1" --gui-password=- --no-port-probing || exit 1
grep -qF "<user>$1</user>" "$GAMES_DIR/config.xml" || exit 1
[ ! -s "$DEFAULT_PW" ] || ! grep -qF "<password>$(cat "$DEFAULT_PW")</password>" "$GAMES_DIR/config.xml" || exit 1
sync
"#;
/// The longest a switch takes: Syncthing's first start makes its keys and then has 15 s to answer.
const SWITCH: Duration = Duration::from_secs(45);

/// The system's files below `root`; the tests have a tree of their own.
#[derive(Clone, Debug)]
pub struct Place {
    root: PathBuf,
}

fn first_line(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()?.lines().next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty())
}

/// The name and state of a process that still runs.
fn process(pid: i32) -> Option<(String, char)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (head, rest) = stat.rsplit_once(')')?;
    let state = rest.trim_start().chars().next().filter(|s| !matches!(s, 'Z' | 'X'))?;
    Some((head.split_once('(')?.1.to_string(), state))
}

impl Place {
    /// The system's own tests move everything with `PAPERPLANE_ROOT`, and so do ours.
    pub fn here() -> Place {
        Place::at(std::env::var_os("PAPERPLANE_ROOT").filter(|r| !r.is_empty()).unwrap_or_else(|| "/".into()))
    }

    pub fn at(root: impl Into<PathBuf>) -> Place {
        Place { root: root.into() }
    }

    fn helper(&self, name: &str) -> PathBuf {
        self.root.join("lib/paperplane").join(name)
    }

    /// Whether this image has the service and the Wi-Fi it needs.
    pub fn available(&self, s: &Service) -> bool {
        use std::os::unix::fs::PermissionsExt;
        let runs = |p: PathBuf| fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        self.root.join("etc/ppwifi/device.conf").is_file()
            && [s.helper, "ppnet"].iter().all(|h| runs(self.helper(h)))
            && s.programs.iter().all(|p| runs(self.root.join(p)))
    }

    /// The saved switch: the service runs whenever there is a network.
    pub fn enabled(&self, s: &Service) -> bool {
        first_line(&self.root.join(s.games).join("enabled")).as_deref() == Some("1")
    }

    /// A file of the service's folder in RAM.
    pub fn run_file(&self, s: &Service, name: &str) -> PathBuf {
        self.root.join(s.run).join(name)
    }

    /// A file of the service's folder on GAMES.
    pub fn games_file(&self, s: &Service, name: &str) -> PathBuf {
        self.root.join(s.games).join(name)
    }

    fn pid(&self, s: &Service) -> Option<(i32, char)> {
        let pid: i32 = first_line(&self.run_file(s, "pid"))?.parse().ok().filter(|p| *p > 1)?;
        let (name, state) = process(pid)?;
        (name == s.comm).then_some((pid, state))
    }

    pub fn running(&self, s: &Service) -> bool {
        self.pid(s).is_some()
    }

    #[cfg(test)]
    pub(crate) fn stands_still(&self, s: &Service) -> bool {
        self.pid(s).is_some_and(|(_, state)| state == 'T')
    }

    /// The last start failed and nothing runs.
    pub fn failed(&self, s: &Service) -> bool {
        !self.running(s) && first_line(&self.run_file(s, "state")).as_deref() == Some("failed")
    }

    /// Runs one of the system's helpers. What it says stays unread: it can hold names, keys and links.
    pub fn call(&self, helper: &str, args: &[&str], timeout: Duration) -> Result<(), String> {
        match crate::proc::status_with_timeout(Command::new(self.helper(helper)).args(args), timeout) {
            Ok(s) if s.success() => Ok(()),
            Ok(_) => Err(format!("{helper} {} failed", args.first().unwrap_or(&""))),
            Err(e) => Err(format!("{helper}: {e}")),
        }
    }

    /// Turns the saved switch, which starts or stops the service. Without a network it only starts later.
    pub fn switch(&self, s: &Service, on: bool) -> Result<(), String> {
        self.call(s.helper, &[if on { "on" } else { "off" }], SWITCH)
    }

    /// The login of Syncthing's web interface, while Syncthing doesn't run.
    pub fn sync_login(&self, user: &str, password: &Path) -> Result<(), String> {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", SYNC_LOGIN]).arg(self.helper(SYNCTHING.helper)).arg(user).arg(password);
        match crate::proc::status_with_timeout(&mut cmd, SWITCH) {
            Ok(s) if s.success() => Ok(()),
            other => {
                println!("sync: no login: {other:?}");
                Err(SYNC_DID_NOT_START.into())
            }
        }
    }

    pub fn helper_of(&self, s: &Service, args: &[&str], timeout: Duration) -> Result<(), String> {
        self.call(s.helper, args, timeout)
    }

    /// The system will start Syncthing now that nothing holds it any more.
    pub fn sync_pending(&self) -> bool {
        self.root.join(PENDING).join("sync").exists()
    }

    fn signal(&self, s: &Service, signal: i32) {
        if let Some((pid, _)) = self.pid(s) {
            // SAFETY: kill(2) on the process group the system made for this service (its session's leader is `pid`).
            unsafe { libc::kill(-pid, signal) };
        }
    }

    /// Where Syncthing finds a folder that pocket-ui knows below `/storage`. Only below GAMES does the system keep a folder
    /// off a games card it wasn't synced on, and `/storage` is unmounted while Syncthing may still run.
    pub fn synced_path(path: &str) -> String {
        for (ours, theirs) in [
            ("/storage/roms/savestates", "/mnt/games/Saves/savestates"),
            ("/storage/roms", "/mnt/games/Roms"),
            ("/storage", "/mnt/games/pocket-ui/storage"),
        ] {
            if let Some(rest) = path.strip_prefix(ours).filter(|r| r.is_empty() || r.starts_with('/')) {
                return format!("{theirs}{rest}");
            }
        }
        path.to_string()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Game,
    /// A restore of older saves, or one that was cut short and has to be finished first.
    Restore,
}

#[derive(Default)]
struct Holds {
    game: bool,
    restore: bool,
}

impl Holds {
    fn flag(&mut self, why: Why) -> &mut bool {
        match why {
            Why::Game => &mut self.game,
            Why::Restore => &mut self.restore,
        }
    }

    fn reason(&self) -> Option<&'static str> {
        // The restore counts: it must outlive the end of a game.
        if self.restore { Some("restore\n") } else { self.game.then_some("game\n") }
    }
}

/// Keeps Syncthing still for as long as anyone asks for it.
pub struct Keeper {
    place: Place,
    holds: Mutex<Holds>,
}

/// The one of this process.
pub fn keeper() -> &'static Keeper {
    static KEEPER: OnceLock<Keeper> = OnceLock::new();
    KEEPER.get_or_init(|| Keeper::new(Place::here()))
}

impl Keeper {
    pub fn new(place: Place) -> Keeper {
        Keeper { place, holds: Mutex::default() }
    }

    fn holds(&self) -> std::sync::MutexGuard<'_, Holds> {
        self.holds.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        let path = self.place.root.join(name);
        let new = path.with_extension("new");
        path.parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(&new, text))
            .and_then(|()| fs::rename(&new, &path))
            .map_err(|e| format!("{name}: {e}"))
    }

    /// Syncthing stands still from here on, or doesn't start. A few files in RAM and a signal: quick enough for a game's
    /// start. With `sure` it also waits until the last write under way is over, and refuses when that can't be seen.
    pub fn hold(&self, why: Why, sure: bool) -> Result<(), String> {
        let mut holds = self.holds();
        let before = std::mem::replace(holds.flag(why), true);
        // First the file, then the signal: a start under way looks for the file after it has written its number.
        let mut result = self.write(HELD, &format!("{}\n", std::process::id()));
        if let Err(e) = self.write(REASON, holds.reason().unwrap_or_default()) {
            println!("sync: {e}");
        }
        self.place.signal(&SYNCTHING, libc::SIGSTOP);
        let limit = Instant::now() + Duration::from_secs(3);
        while sure && result.is_ok() && self.place.pid(&SYNCTHING).is_some_and(|(_, state)| !matches!(state, 'T' | 't')) {
            if Instant::now() >= limit {
                result = Err("Syncthing doesn't pause".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if result.is_err() && sure && !before {
            self.let_go(holds, why);
        }
        result
    }

    pub fn holds_any(&self) -> bool {
        self.holds().reason().is_some()
    }

    pub fn release(&self, why: Why) {
        self.let_go(self.holds(), why);
    }

    fn let_go(&self, mut holds: std::sync::MutexGuard<'_, Holds>, why: Why) {
        if !std::mem::replace(holds.flag(why), false) {
            return;
        }
        self.settle(&holds);
    }

    fn pending(&self) -> bool {
        fs::read_dir(self.place.root.join(PENDING)).is_ok_and(|mut d| d.next().is_some())
    }

    /// Nobody asks any more: Syncthing goes on, and what the system held back starts.
    fn settle(&self, holds: &Holds) {
        if let Some(reason) = holds.reason() {
            let _ = self.write(REASON, reason);
            return;
        }
        let root = &self.place.root;
        for file in [HELD, REASON] {
            if let Err(e) = fs::remove_file(root.join(file)) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    println!("sync: {file}: {e}");
                }
            }
        }
        // Tailscale is never stopped here, but one that starts just as a game does stops itself.
        for s in [&SYNCTHING, &TAILSCALE] {
            self.place.signal(s, libc::SIGCONT);
        }
        if self.pending() {
            let place = self.place.clone();
            std::thread::spawn(move || {
                if let Err(e) = place.call("ppnet", &["release"], SWITCH) {
                    println!("sync: {e}");
                }
            });
        }
    }

    /// At the start: what a pocket-ui that ended in the middle of a game or a restore left standing still. `busy` says that
    /// a restore still has to be finished, and then it stays so.
    pub fn recover(&self, busy: bool) {
        if busy {
            if let Err(e) = self.hold(Why::Restore, false) {
                println!("sync: {e}");
            }
            return;
        }
        let holds = self.holds();
        let stopped = [&SYNCTHING, &TAILSCALE].iter().any(|s| self.place.pid(s).is_some_and(|(_, state)| state == 'T'));
        // `game-end` starts only Syncthing of what was held back.
        if holds.reason().is_none() && (stopped || self.place.root.join(HELD).exists() || self.pending()) {
            self.settle(&holds);
        }
    }

    /// After a game: waits for a Syncthing that the game held back, so that the scan finds it.
    pub fn wait_for_start(&self) {
        let limit = Instant::now() + SWITCH;
        while self.place.sync_pending() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

#[cfg(all(test, target_os = "linux", feature = "brick"))]
#[path = "services_tests.rs"]
pub(crate) mod tests;
