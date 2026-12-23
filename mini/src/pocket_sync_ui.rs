//! The Pocket Sync page (Settings > Connections > Pocket Sync): pair with a handheld nearby, then sync a recently played
//! game's save with A. Made when the page opens and dropped when it closes; at most one background worker runs at a
//! time, and a cancelled worker must exit before another can start. B stops a running action and waits for its actual
//! outcome so a local commit that finished before cancellation is always reported accurately.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pocket_ui::pocket_sync::net::{Found, Me, Peer};

use crate::input::Key;
use crate::pocket_sync::{self as sync, Choice, Done, Fail, Game, Gate, Look, Question};

/// Recently played games listed under the pairing row.
pub const GAMES_MAX: usize = 8;
/// How long "who is there?" waits for answers.
const LOOK_FOR: Duration = Duration::from_millis(1500);

/// A game on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameRow {
    pub title: String,
    pub system: String,
    pub path: PathBuf,
    pub state: Option<String>,
    pub romm: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum View {
    List,
    Finding,
    Found(Vec<Found>),
    Code { found: Found, digits: [u8; 6], at: usize },
    Working(String),
    Ask { row: usize, game: Game, q: Box<Question> },
}

#[derive(Clone)]
pub struct Env {
    pub data: PathBuf,
    pub sd: PathBuf,
    pub builtin: bool,
    pub gate: Arc<Gate>,
    pub wifi: bool,
}

#[allow(clippy::large_enum_variant)]
enum Out {
    Found(Vec<Found>),
    Paired(Result<Peer, Fail>),
    Synced(usize, Result<(Look, Game), Fail>),
    Answered(usize, Result<Done, Fail>),
}

struct Job {
    out: Arc<Mutex<Option<Out>>>,
    cancel: Arc<AtomicBool>,
    /// True after the user pressed B/Menu; we wait for the worker's real outcome before spawning
    /// another worker or claiming nothing changed.
    cancelling: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key2 {
    Nothing,
    Changed,
    Close,
}

pub struct Page {
    pub view: View,
    pub sel: usize,
    pub top: usize,
    pub peer: Option<Peer>,
    pub games: Vec<GameRow>,
    pub line: Option<String>,
    pub forget_armed: bool,
    me: Option<Me>,
    job: Option<Job>,
    /// Held `true` for the full lifetime of the worker thread so a second worker can never overlap.
    worker_alive: Arc<AtomicBool>,
}

impl Page {
    pub fn open(env: &Env, recent: Vec<GameRow>) -> Page {
        if let Ok(me) = sync::me(&env.data) {
            let _ = sync::recover_pending(&env.sd, &env.data, &me);
        }
        let games: Vec<GameRow> = recent.into_iter().filter(|g| sync::SYSTEMS.contains(&g.system.as_str())).take(GAMES_MAX).collect();
        let peer = sync::paired(&env.data);
        let line = peer.as_ref().filter(|p| !p.is_v2()).map(|_| "Pair again to sync with this handheld.".into());
        Page {
            view: View::List,
            sel: 0,
            top: 0,
            peer,
            games,
            line,
            forget_armed: false,
            me: None,
            job: None,
            worker_alive: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn rows(&self) -> usize {
        1 + if self.peer.is_some() { self.games.len() } else { 0 }
    }

    /// True while a worker thread is running (including while winding down after cancel).
    pub fn busy(&self) -> bool {
        self.job.is_some() || self.worker_alive.load(Ordering::Acquire)
    }

    fn peer_name(&self) -> String {
        self.peer.as_ref().map_or_else(|| "the other handheld".to_string(), |p| p.name.clone())
    }

    fn start(&mut self, f: impl FnOnce(&Arc<AtomicBool>) -> Out + Send + 'static) -> bool {
        if self.busy() || self.worker_alive.swap(true, Ordering::AcqRel) {
            self.line = Some("Waiting for the previous sync to stop".into());
            return false;
        }
        let out = Arc::new(Mutex::new(None));
        let cancel = Arc::new(AtomicBool::new(false));
        let alive = self.worker_alive.clone();
        let (o, c) = (out.clone(), cancel.clone());
        let spawned = std::thread::Builder::new().name("pocket-sync".into()).stack_size(512 << 10).spawn(move || {
            struct AliveGuard(Arc<AtomicBool>);
            impl Drop for AliveGuard {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _guard = AliveGuard(alive);
            let r = f(&c);
            *o.lock().unwrap_or_else(|e| e.into_inner()) = Some(r);
        });
        match spawned {
            Ok(_) => {
                self.job = Some(Job { out, cancel, cancelling: false });
                true
            }
            Err(_) => {
                self.worker_alive.store(false, Ordering::Release);
                self.view = View::List;
                self.line = Some("Not started: the handheld is short of memory".into());
                false
            }
        }
    }

    /// Signals cancellation without discarding the active job handle, so no second worker can spawn
    /// before this one finishes and any completed local commit is reported accurately.
    pub fn stop(&mut self) {
        if let Some(j) = self.job.as_mut() {
            j.cancel.store(true, Ordering::SeqCst);
            j.cancelling = true;
        }
    }

    fn me(&mut self, env: &Env) -> Result<Me, Fail> {
        if let Some(m) = &self.me {
            return Ok(m.clone());
        }
        let m = sync::me(&env.data)?;
        self.me = Some(m.clone());
        Ok(m)
    }

    /// Checks whether the running worker finished and updates view & status accurately.
    pub fn poll(&mut self) -> bool {
        let (out, was_cancelling) = match self.job.as_ref() {
            Some(j) => match j.out.lock().unwrap_or_else(|e| e.into_inner()).take() {
                Some(out) => (out, j.cancelling),
                None => return false,
            },
            None => return false,
        };
        self.job = None;
        let name = self.peer_name();
        match out {
            Out::Found(list) => {
                if was_cancelling {
                    self.line = Some("Stopped. Nothing was changed".into());
                    self.view = View::List;
                } else {
                    self.sel = 0;
                    self.view = View::Found(list);
                }
            }
            Out::Paired(Ok(p)) => {
                self.line = Some(format!("Paired with {}", p.name));
                self.peer = Some(p);
                self.view = View::List;
                self.sel = 0;
            }
            Out::Paired(Err(Fail::WrongCode)) => {
                self.line = Some("Wrong code. Try again".into());
                if let View::Working(_) = self.view {
                    self.view = View::List;
                }
            }
            Out::Paired(Err(f)) => {
                self.line = Some(fail_words(&f, "the other handheld"));
                self.view = View::List;
            }
            Out::Synced(row, Ok((Look::Ask(q), game))) => {
                if was_cancelling {
                    self.line = Some("Stopped. Nothing was changed".into());
                    self.view = View::List;
                } else {
                    self.sel = 0;
                    self.view = View::Ask { row, game, q };
                }
            }
            // Even if cancel was pressed late, report the actual completed commit honestly!
            Out::Synced(row, Ok((Look::Done(d), _))) | Out::Answered(row, Ok(d)) => {
                let w = done_words(&d, &name);
                if let Some(g) = self.games.get_mut(row) {
                    g.state = Some(short_done(&d).into());
                }
                self.line = Some(w);
                self.view = View::List;
            }
            Out::Synced(row, Err(f)) | Out::Answered(row, Err(f)) => {
                if let Some(g) = self.games.get_mut(row) {
                    g.state = Some("Not synced".into());
                }
                self.line = Some(fail_words(&f, &name));
                self.view = View::List;
            }
        }
        true
    }

    pub fn key(&mut self, key: Key, env: &Env) -> Key2 {
        let view = std::mem::replace(&mut self.view, View::List);
        let (view, out) = self.key_in(view, key, env);
        self.view = view;
        out
    }

    fn key_in(&mut self, view: View, key: Key, env: &Env) -> (View, Key2) {
        use Key2::*;
        if !matches!(key, Key::X) {
            self.forget_armed = false;
        }
        match view {
            View::List => {
                let n = self.rows();
                self.sel = self.sel.min(n - 1);
                match key {
                    Key::Up => self.sel = (self.sel + n - 1) % n,
                    Key::Down => self.sel = (self.sel + 1) % n,
                    Key::B | Key::Menu | Key::Start => return (View::List, Close),
                    Key::A if !env.wifi => self.line = Some("Turn on Wi-Fi first".into()),
                    Key::A if self.sel == 0 => {
                        self.line = None;
                        if self.start(|_| Out::Found(sync::nearby(LOOK_FOR))) {
                            return (View::Finding, Changed);
                        }
                    }
                    Key::A if self.games.get(self.sel - 1).is_some_and(|g| g.romm) => {
                        self.line = Some("RomM keeps this save in step. Pocket Sync leaves it alone".into());
                    }
                    Key::A => return self.sync_row(self.sel - 1, env),
                    Key::X if self.sel == 0 && self.peer.is_some() => {
                        if !self.forget_armed {
                            self.forget_armed = true;
                            self.line = Some(format!("Press X again to forget {}", self.peer_name()));
                        } else {
                            self.forget_armed = false;
                            self.line = Some(match sync::forget(&env.data) {
                                Ok(()) => format!("{} forgotten", self.peer_name()),
                                Err(f) => fail_words(&f, &self.peer_name()),
                            });
                            self.peer = sync::paired(&env.data);
                            self.sel = 0;
                        }
                    }
                    _ => return (View::List, Nothing),
                }
                (View::List, Changed)
            }
            View::Finding | View::Working(_) => match key {
                Key::B | Key::Menu => {
                    self.stop();
                    (View::Working("Stopping sync".into()), Changed)
                }
                _ => (view, Nothing),
            },
            View::Found(list) => match key {
                Key::Up if !list.is_empty() => {
                    self.sel = (self.sel + list.len() - 1) % list.len();
                    if self.line.as_deref() == Some("Update pocket-ui on both handhelds to sync.") {
                        self.line = None;
                    }
                    (View::Found(list), Changed)
                }
                Key::Down if !list.is_empty() => {
                    self.sel = (self.sel + 1) % list.len();
                    if self.line.as_deref() == Some("Update pocket-ui on both handhelds to sync.") {
                        self.line = None;
                    }
                    (View::Found(list), Changed)
                }
                Key::A if !list.is_empty() => {
                    let found = list[self.sel.min(list.len() - 1)].clone();
                    if !found.compatible() {
                        self.line = Some("Update pocket-ui on both handhelds to sync.".into());
                        (View::Found(list), Changed)
                    } else {
                        self.line = None;
                        (View::Code { found, digits: [0; 6], at: 0 }, Changed)
                    }
                }
                Key::A | Key::Y => {
                    if self.start(|_| Out::Found(sync::nearby(LOOK_FOR))) {
                        (View::Finding, Changed)
                    } else {
                        (View::List, Changed)
                    }
                }
                Key::B | Key::Menu => {
                    self.sel = 0;
                    (View::List, Changed)
                }
                _ => (View::Found(list), Nothing),
            },
            View::Code { found, mut digits, mut at } => {
                match key {
                    Key::Up => digits[at] = (digits[at] + 1) % 10,
                    Key::Down => digits[at] = (digits[at] + 9) % 10,
                    Key::Left => at = at.saturating_sub(1),
                    Key::Right if at < 5 => at += 1,
                    Key::A if at < 5 => at += 1,
                    Key::A => {
                        let me = match self.me(env) {
                            Ok(m) => m,
                            Err(f) => {
                                self.line = Some(fail_words(&f, &found.name));
                                return (View::List, Changed);
                            }
                        };
                        let code: String = digits.iter().map(|d| char::from(b'0' + d)).collect();
                        let (data, addr, expected_id, name) = (env.data.clone(), found.addr, found.id.clone(), found.name.clone());
                        if self.start(move |c| Out::Paired(sync::pair_expected(&data, &me, addr, &code, Some(&expected_id), c))) {
                            self.line = None;
                            return (View::Working(format!("Pairing with {name}")), Changed);
                        }
                        return (View::List, Changed);
                    }
                    Key::B | Key::Menu => return (View::List, Changed),
                    _ => return (View::Code { found, digits, at }, Nothing),
                }
                (View::Code { found, digits, at }, Changed)
            }
            View::Ask { row, game, q } => {
                match key {
                    Key::Up => self.sel = (self.sel + 2) % 3,
                    Key::Down => self.sel = (self.sel + 1) % 3,
                    Key::A => {
                        let choice = [Choice::KeepHere, Choice::UseTheirs, Choice::KeepBoth][self.sel.min(2)];
                        return self.answer_row(row, game, *q, choice, env);
                    }
                    Key::B | Key::Menu => {
                        self.line = Some("Nothing was changed. The next sync asks again".into());
                        self.sel = row + 1;
                        return (View::List, Changed);
                    }
                    _ => return (View::Ask { row, game, q }, Nothing),
                }
                (View::Ask { row, game, q }, Changed)
            }
        }
    }

    fn sync_row(&mut self, row: usize, env: &Env) -> (View, Key2) {
        let (Some(g), Some(peer)) = (self.games.get(row).cloned(), self.peer.clone()) else { return (View::List, Key2::Nothing) };
        let me = match self.me(env) {
            Ok(m) => m,
            Err(f) => {
                self.line = Some(fail_words(&f, &peer.name));
                return (View::List, Key2::Changed);
            }
        };
        let env2 = env.clone();
        self.line = None;
        let title = self.games[row].title.clone();
        if self.start(move |cancel| {
            let r = Game::resolve(&env2.sd, &env2.data, env2.builtin, &g.system, &g.path).and_then(|game| {
                let ctx = sync::Ctx { data: &env2.data, me: &me, peer: &peer, gate: &env2.gate, cancel: cancel.clone() };
                sync::sync(&ctx, &game).map(|l| (l, game))
            });
            Out::Synced(row, r)
        }) {
            (View::Working(format!("Syncing {title}")), Key2::Changed)
        } else {
            (View::List, Key2::Changed)
        }
    }

    fn answer_row(&mut self, row: usize, game: Game, q: Question, choice: Choice, env: &Env) -> (View, Key2) {
        let (Some(peer), Ok(me)) = (self.peer.clone(), self.me(env)) else { return (View::List, Key2::Changed) };
        let env2 = env.clone();
        self.sel = row + 1;
        if self.start(move |cancel| {
            let ctx = sync::Ctx { data: &env2.data, me: &me, peer: &peer, gate: &env2.gate, cancel: cancel.clone() };
            Out::Answered(row, sync::answer(&ctx, &game, &q, choice))
        }) {
            (View::Working("Saving your choice".into()), Key2::Changed)
        } else {
            (View::List, Key2::Changed)
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn short_done(d: &Done) -> &'static str {
    match d {
        Done::InStep | Done::KeptHere | Done::TookTheirs => "In step",
        Done::TookTheirsLocal => "Updated here",
        Done::Sent => "Sent",
        Done::Fetched => "Received",
        Done::KeptBoth => "Both kept",
        Done::Offered | Done::WaitingThere => "Choose there",
        Done::NoSaves => "No save yet",
    }
}

pub fn done_words(d: &Done, peer: &str) -> String {
    match d {
        Done::InStep => format!("The same save as on {peer}"),
        Done::Sent => format!("Save given to {peer}"),
        Done::Fetched => format!("New save from {peer}. A replaced save is in sync-backups"),
        Done::KeptHere => format!("Your save went to {peer}. Theirs is in sync-backups"),
        Done::TookTheirs => format!("Using the save from {peer}. Yours is in sync-backups"),
        Done::TookTheirsLocal => format!("Updated here from {peer}. Sync again to confirm there"),
        Done::KeptBoth => format!("Nothing replaced. The save from {peer} is in sync-backups"),
        Done::Offered => format!("Two saves: choose on {peer}"),
        Done::WaitingThere => format!("Choose between the two saves on {peer} first"),
        Done::NoSaves => "No save yet on either handheld".into(),
    }
}

pub fn fail_words(f: &Fail, peer: &str) -> String {
    match f {
        Fail::Unreachable => format!("{peer} did not answer. Is Pocket Sync on there?"),
        Fail::TimedOut => "The connection dropped. Nothing was changed".into(),
        Fail::BusyThere => format!("A game is running on {peer}"),
        Fail::Unpaired => "Pair again to sync with this handheld.".into(),
        Fail::Incompatible => "Update pocket-ui on both handhelds to sync.".into(),
        Fail::Bad => format!("{peer} could not be verified. Nothing was changed"),
        Fail::WrongCode => "Wrong code. Try again".into(),
        Fail::NoCode => "That handheld shows no code now".into(),
        Fail::IndexTooBig => format!("{peer} has too many saves to read here"),
        Fail::System => "Pocket Sync covers Game Boy, GBC, GBA, NES and SNES".into(),
        Fail::Clock => "This game keeps a clock file. Not synced".into(),
        Fail::TooBig => "This save is too big to sync".into(),
        Fail::SizeDiffers => "The saves have different sizes (another emulator). Not synced".into(),
        Fail::Changed => "The save changed meanwhile. Try again".into(),
        Fail::NoGameThere => format!("{peer} does not have this game"),
        Fail::Stopped => "Stopped. Nothing was changed".into(),
        Fail::Locked => "Another sync is running".into(),
        Fail::Record => "The sync record could not be read".into(),
        Fail::Unclear(_) => "This game's save place is not clear. Not synced".into(),
        Fail::Disk(_) => "The card refused a write".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Env {
        let d = std::env::temp_dir().join(format!("mini-pocket-sync-ui-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Env { data: d.join("data"), sd: d.join("sd"), builtin: false, gate: Arc::new(Gate::default()), wifi: true }
    }

    fn row(title: &str, system: &str) -> GameRow {
        GameRow { title: title.into(), system: system.into(), path: PathBuf::from(format!("/sd/Roms/X/{title}")), state: None, romm: false }
    }

    #[test]
    fn unpaired_shows_only_the_pairing_row_and_only_systems_it_syncs() {
        let e = env("rows");
        let p = Page::open(&e, vec![row("Emerald", "gba"), row("Tekken", "psx"), row("Zelda", "snes")]);
        assert_eq!(p.rows(), 1, "no games before pairing");
        assert_eq!(p.games.iter().map(|g| g.title.as_str()).collect::<Vec<_>>(), ["Emerald", "Zelda"]);
        assert!(!p.busy(), "nothing runs when the page opens");
    }

    #[test]
    fn the_code_is_typed_with_the_dpad_and_b_goes_back_without_pairing() {
        let e = env("code");
        let mut p = Page::open(&e, Vec::new());
        let found = Found { id: "B1".into(), name: "Brick".into(), addr: "127.0.0.1:9".parse().unwrap(), pairing: true, proto: 2 };
        p.view = View::Found(vec![found.clone()]);
        assert_eq!(p.key(Key::A, &e), Key2::Changed);
        for k in [Key::Up, Key::Up, Key::Right, Key::Down, Key::Right, Key::Up] {
            p.key(k, &e);
        }
        assert_eq!(p.view, View::Code { found, digits: [2, 9, 1, 0, 0, 0], at: 2 });
        p.key(Key::B, &e);
        assert_eq!(p.view, View::List);
        assert_eq!(p.peer, None);
    }

    #[test]
    fn a_game_romm_keeps_in_step_is_never_synced_here() {
        let e = env("romm");
        let mut p = Page::open(&e, vec![GameRow { romm: true, ..row("Emerald", "gba") }]);
        p.peer = Some(Peer { id: "B1".into(), name: "Brick".into(), addr: "127.0.0.1:9".into(), key: [1; 32], proto: 2 });
        p.key(Key::Down, &e);
        p.key(Key::A, &e);
        assert!(!p.busy(), "no sync starts");
        assert_eq!(p.view, View::List);
        assert_eq!(p.line.as_deref(), Some("RomM keeps this save in step. Pocket Sync leaves it alone"));
    }

    #[test]
    fn without_wifi_nothing_starts_and_the_page_says_why() {
        let mut e = env("nowifi");
        e.wifi = false;
        let mut p = Page::open(&e, Vec::new());
        p.key(Key::A, &e);
        assert!(!p.busy());
        assert_eq!(p.line.as_deref(), Some("Turn on Wi-Fi first"));
    }

    #[test]
    fn cancelled_worker_blocks_second_worker_and_reports_actual_completion() {
        let e = env("cancel-wait");
        let mut p = Page::open(&e, vec![row("Emerald", "gba")]);
        let gate_go = Arc::new(AtomicBool::new(false));
        let go2 = gate_go.clone();
        let sd2 = e.sd.clone();
        assert!(p.start(move |_c| {
            while !go2.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            Out::Synced(0, Ok((Look::Done(Done::Fetched), Game::at(&sd2, "gba", &sd2.join("Roms/GBA/Emerald.gba"), sd2.join("Saves/Emerald.srm"), sd2.join("Saves/Emerald.rtc")).unwrap_or_else(|_| panic!()))))
        }));
        p.view = View::Working("Syncing Emerald".into());
        // Pressing B requests stop, keeps busy, and does NOT claim "Nothing was changed" yet!
        let _ = p.key(Key::B, &e);
        assert!(p.busy(), "still busy while worker unwinds");
        assert_ne!(p.line.as_deref(), Some("Stopped. Nothing was changed"));
        // Starting a second worker while the first is still unwinding is refused!
        assert!(!p.start(|_| Out::Found(Vec::new())), "must not overlap two workers on 128 MB hardware");
        // Release worker and clean up cleanly.
        std::fs::create_dir_all(e.sd.join("Roms/GBA")).unwrap();
        gate_go.store(true, Ordering::Release);
        for _ in 0..200 {
            if p.poll() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // Wait for AliveGuard drop.
        for _ in 0..200 {
            if !p.busy() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!p.busy());
        assert!(p.line.as_deref().is_some_and(|l| l.contains("New save")), "must report actual completed commit: {:?}", p.line);
    }

    #[test]
    fn incompatible_nearby_peer_and_legacy_v1_peer_show_clear_guidance() {
        let e = env("compat-ui");
        // Legacy v1 peers.json (no "v" field) opens with a clear re-pair prompt without deleting peers.json.
        std::fs::create_dir_all(e.data.join("pocket-sync")).unwrap();
        let peers_path = e.data.join("pocket-sync/peers.json");
        std::fs::write(
            &peers_path,
            format!(r#"{{"peers":[{{"id":"OLD1","name":"Old Brick","addr":"127.0.0.1:9","key":"{}"}}]}}"#, "ab".repeat(32)),
        )
        .unwrap();
        let mut p = Page::open(&e, vec![row("Emerald", "gba")]);
        assert!(p.peer.as_ref().is_some_and(|peer| !peer.is_v2()));
        assert_eq!(p.line.as_deref(), Some("Pair again to sync with this handheld."));
        assert!(peers_path.exists(), "legacy peers.json is never silently deleted");

        // Incompatible discovered handheld refuses code entry and shows update message.
        let old = Found { id: "OLD1".into(), name: "Old Brick".into(), addr: "127.0.0.1:9".parse().unwrap(), pairing: true, proto: 1 };
        let cur = Found { id: "NEW2".into(), name: "New Plus".into(), addr: "127.0.0.1:9".parse().unwrap(), pairing: true, proto: 2 };
        p.view = View::Found(vec![old, cur.clone()]);
        p.sel = 0;
        assert_eq!(p.key(Key::A, &e), Key2::Changed);
        assert!(matches!(p.view, View::Found(_)), "must stay on Found view");
        assert_eq!(p.line.as_deref(), Some("Update pocket-ui on both handhelds to sync."));
        p.key(Key::Down, &e);
        assert_eq!(p.line, None);
        p.key(Key::A, &e);
        assert_eq!(p.view, View::Code { found: cur, digits: [0; 6], at: 0 });
    }

    #[test]
    fn every_line_is_short_plain_and_without_dashes() {
        let fails = [
            Fail::Unreachable, Fail::TimedOut, Fail::BusyThere, Fail::Unpaired, Fail::Incompatible, Fail::Bad, Fail::WrongCode, Fail::NoCode, Fail::IndexTooBig,
            Fail::System, Fail::Clock, Fail::TooBig, Fail::SizeDiffers, Fail::Changed, Fail::NoGameThere, Fail::Stopped, Fail::Locked,
            Fail::Record, Fail::Unclear("x".into()), Fail::Disk("x".into()),
        ];
        let dones = [
            Done::InStep, Done::Sent, Done::Fetched, Done::KeptHere, Done::TookTheirs, Done::TookTheirsLocal,
            Done::KeptBoth, Done::Offered, Done::WaitingThere, Done::NoSaves,
        ];
        let lines: Vec<String> = fails.iter().map(|f| fail_words(f, "TrimUI Brick")).chain(dones.iter().map(|d| done_words(d, "TrimUI Brick"))).collect();
        for l in &lines {
            assert!(!l.is_empty() && l.chars().count() <= 72, "{l}");
            assert!(!l.contains('\u{2014}') && !l.contains('\u{2013}') && !l.contains(" - "), "{l}");
        }
    }
}
