//! Updates as the shelf shows them (Settings › Updates, the quiet line on Home) and the threads that do the work
//! (`update.rs`): a look at the channel while Wi-Fi is up, the download and swap when the player says so, an update file
//! found on the card at start. The shell paints again when the state changed (`take_fresh`) and starts the new version
//! when an update is in place (`Restarting`): the app's own `launch.sh` again, in this process.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use crate::update::{self, MiniRelease};
use crate::words::t;

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    /// Not looked yet in this run.
    Idle,
    Checking,
    UpToDate,
    Available(MiniRelease),
    Downloading(u64, u64),
    /// In place: the mini ends and the new version comes up.
    Restarting(String),
    Failed(String),
    NoWifi,
    /// The starter went back: this version did not come up.
    RolledBack(String),
}

pub struct Updates {
    pub state: Arc<Mutex<State>>,
    fresh: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    pub url: String,
    /// The card's test channel is in use (`update::test_channel`).
    pub test: bool,
    pub pak: PathBuf,
    pub data: PathBuf,
    pub sd: PathBuf,
    pub current: String,
}

impl Updates {
    pub fn new(sd: &Path, data: &Path) -> Updates {
        let pak = std::env::var_os("POCKET_MINI_PAK").map(PathBuf::from).unwrap_or_else(|| sd.join("Apps/pocket-ui mini.pak"));
        let channel = update::test_channel(sd);
        let test = channel.is_some();
        let url = channel.or_else(|| std::env::var("POCKET_MINI_UPDATE_URL").ok().filter(|u| !u.is_empty())).unwrap_or_else(|| update::CHANNEL.to_string());
        let current = update::installed_version(&pak);
        let state = match update::take_rolled_back(data) {
            Some(v) => State::RolledBack(v),
            None => State::Idle,
        };
        Updates { state: Arc::new(Mutex::new(state)), fresh: Default::default(), busy: Default::default(), url, test, pak, data: data.to_path_buf(), sd: sd.to_path_buf(), current }
    }

    pub fn get(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    fn set(state: &Arc<Mutex<State>>, fresh: &AtomicBool, s: State) {
        *state.lock().unwrap() = s;
        fresh.store(true, Relaxed);
    }

    pub fn take_fresh(&self) -> bool {
        self.fresh.swap(false, Relaxed)
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Relaxed)
    }

    /// The release to offer on Home: a later version, not one that already failed to start here.
    pub fn offer(&self) -> Option<MiniRelease> {
        match self.get() {
            State::Available(r) if update::skipped(&self.data).as_deref() != Some(r.version.as_str()) => Some(r),
            _ => None,
        }
    }

    /// A look at the channel (on a thread). `quiet`: the automatic one, only while Wi-Fi is up and when due.
    pub fn check(&self, quiet: bool) {
        if self.busy() {
            return;
        }
        let local = self.url.starts_with("file://");
        if !local && !crate::net::up() {
            if !quiet {
                Self::set(&self.state, &self.fresh, State::NoWifi);
            }
            return;
        }
        if quiet && !update::due(&self.data) {
            return;
        }
        let (state, fresh, busy, url, data, current, test) = (self.state.clone(), self.fresh.clone(), self.busy.clone(), self.url.clone(), self.data.clone(), self.current.clone(), self.test);
        busy.store(true, Relaxed);
        Self::set(&state, &fresh, State::Checking);
        let _ = std::thread::Builder::new().name("update-check".into()).stack_size(512 * 1024).spawn(move || {
            lowest_priority();
            let s = match update::check(&url, &data, test) {
                Ok(Some(rel)) if update::offers(&rel, &current) && update::skipped(&data).as_deref() != Some(rel.version.as_str()) => {
                    crate::log(&format!("update: {} offered (this card has {current}); {} files listed", rel.version, rel.files.len()));
                    State::Available(rel)
                }
                Ok(Some(rel)) => {
                    crate::log(&format!("update: the channel has {}, this card {current}: nothing to do", rel.version));
                    State::UpToDate
                }
                Ok(None) => {
                    crate::log("update: the channel has no list yet: nothing to do");
                    State::UpToDate
                }
                Err(e) => {
                    crate::log(&format!("update: {e}"));
                    State::Failed(e)
                }
            };
            update::note_checked(&data);
            busy.store(false, Relaxed);
            Self::set(&state, &fresh, s);
        });
    }

    /// Download what changed and swap it in (on a thread); then `Restarting`.
    pub fn install(&self) {
        let State::Available(rel) = self.get() else { return };
        if self.busy() {
            return;
        }
        let (state, fresh, busy, url, pak, data, test) = (self.state.clone(), self.fresh.clone(), self.busy.clone(), self.url.clone(), self.pak.clone(), self.data.clone(), self.test);
        busy.store(true, Relaxed);
        Self::set(&state, &fresh, State::Downloading(0, rel.files.iter().map(|f| f.size).sum()));
        let _ = std::thread::Builder::new().name("update-install".into()).stack_size(512 * 1024).spawn(move || {
            let mut last = std::time::Instant::now();
            let r = update::update_from(&url, &rel, &pak, &data, test, &mut |done, total| {
                if last.elapsed().as_millis() > 200 {
                    last = std::time::Instant::now();
                    Self::set(&state, &fresh, State::Downloading(done, total));
                }
            });
            busy.store(false, Relaxed);
            Self::set(&state, &fresh, match r {
                Ok(_) => State::Restarting(rel.version.clone()),
                Err(e) => {
                    crate::log(&format!("update {}: {e}", rel.version));
                    State::Failed(e)
                }
            });
        });
    }

    /// An update file in the card's top folder: installed now (on a thread), whatever the network.
    pub fn from_card(&self) -> bool {
        let Some(zip) = update::card_files(&self.sd).pop() else { return false };
        let (state, fresh, busy, pak, data) = (self.state.clone(), self.fresh.clone(), self.busy.clone(), self.pak.clone(), self.data.clone());
        busy.store(true, Relaxed);
        Self::set(&state, &fresh, State::Downloading(0, 0));
        let _ = std::thread::Builder::new().name("update-card".into()).stack_size(512 * 1024).spawn(move || {
            let r = update::update_from_card(&zip, &pak, &data);
            busy.store(false, Relaxed);
            Self::set(&state, &fresh, match r {
                Ok(v) => State::Restarting(v),
                Err(e) => {
                    crate::log(&format!("update file {}: {e}", zip.display()));
                    State::Failed(e)
                }
            });
        });
        true
    }

    /// The Updates row's value in Settings.
    pub fn value(&self) -> String {
        match self.get() {
            State::UpToDate => t("Up to date"),
            State::Idle => t("Look now"),
            State::Checking => t("Looking…"),
            State::Available(r) => format!("{} {}", t("Update"), r.version),
            State::Downloading(d, total) if total > 0 => format!("{:.1} / {:.1} MB", d as f64 / 1e6, total as f64 / 1e6),
            State::Downloading(..) => t("Installing…"),
            State::Restarting(_) => t("Starting…"),
            State::Failed(_) => t("Try again"),
            State::NoWifi => t("No Wi-Fi"),
            State::RolledBack(_) => t("Look now"),
        }
    }

    /// The line under the row: the version on the card and what happened. `wifi`: the handheld has Wi-Fi (without it
    /// an update comes as a file on the card); `onion`: the card runs OnionOS, whose own menu switches the Wi-Fi.
    pub fn about(&self, wifi: bool, onion: bool) -> String {
        let v = format!("{} {}", t("Version"), self.current);
        match self.get() {
            State::Available(r) => format!("{v} · {} {}", t("Update available:"), r.version),
            State::UpToDate => format!("{v} · {}", t("This is the newest")),
            State::Failed(e) => format!("{v} · {}", t(&e)),
            State::NoWifi if wifi && onion => format!("{v} · {}", t("Turn Wi-Fi on in OnionOS's menu, or put the update file on the card")),
            State::NoWifi if wifi => format!("{v} · {}", t("Turn Wi-Fi on in Allium's list (MENU), or put the update file on the card")),
            State::NoWifi => format!("{v} · {}", t("Put the update file in the card's top folder")),
            State::RolledBack(b) => format!("{v} · {b} {}", t("didn't start, so it was taken back")),
            State::Restarting(n) => format!("{v} → {n}"),
            _ if self.test => format!("{v} · {} {}", t("Test channel:"), self.url),
            _ if wifi => format!("{v} · {}", t("Over Wi-Fi, or as a file on the card")),
            _ => format!("{v} · {}", t("As a file in the card's top folder")),
        }
    }

    /// The quiet line on Home, when there is something to say.
    pub fn home_line(&self) -> Option<String> {
        match self.get() {
            State::RolledBack(v) => Some(format!("{v} {}", t("didn't start, so it was taken back"))),
            State::Restarting(v) => Some(format!("{} {v}…", t("Installing"))),
            State::Downloading(..) => Some(t("Installing…")),
            _ => self.offer().map(|r| format!("{} {} · START", t("Update"), r.version)),
        }
    }
}

pub fn lowest_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscalls on this thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
    }
}
