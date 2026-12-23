//! Players of pocket-core games: which controller is player 1 to 4 (couch co-op with Bluetooth controllers), and the
//! input of each player as pocket-core reads it (`Inputs`). See docs/user/pause-menu.md#players and
//! docs/HOST.md ("Players").
//!
//! - **Order** (`<data>/players.json`, `{"order": [...]}`): controller keys (`pad::Controller::key`) in player order,
//!   as last chosen on the pause menu's Players page; `""` for a player left without a controller. Only pocket-ui
//!   writes it. Without one the Pocket's own controls are player 1.
//! - **Seats**: who is which player in the running game, kept by pocket-core. At the start everyone connected is
//!   seated by the remembered order with the gaps closed (`Mode::Compact`): an absent controller reserves nothing,
//!   so a pad that is off, or the same pad in another mode (a new identity), never pushes the one in hand to a later
//!   player (06.11., 8BitDo Lite 2 in D and S mode; ROCKNIX's EmulationStation seats the same way at each launch).
//!   Then the controllers the order doesn't name: the Pocket first, then in the order they connected. During the
//!   game a controller that goes away leaves its seat empty (that player gets no input) and gets it back when it
//!   reconnects; a new one takes the lowest seat nobody had in this game. The Players page's choice is taken exactly
//!   as chosen (`Mode::Exact`) for the running game. Forgetting a controller (Settings › Connections › Bluetooth)
//!   takes it out of the order (`Order::forget`).
//! - pocket-core writes the seats to `SEATS_FILE` whenever they change; the Players page shows that file.
//!
//! Only gamepads (and the Pocket) are players: a headset's volume keys are a controller of their own but take no
//! seat. More than four gamepads: the fifth waits until the Players page assigns it a seat.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::controls::{self, Sticks};
use crate::pad::{Axis, Controller, Mux, PadEvent};
use crate::rumble;

/// Players pocket-core gives input to (libretro ports 0 to 3).
pub const MAX: usize = 4;
/// The order, in pocket-ui's data directory.
pub const FILE: &str = "players.json";
/// pocket-core's seats of the running game (`write_seats`), read by the Players page.
pub const SEATS_FILE: &str = "/tmp/pocket-core.players.json";
/// Runtime effective player order written while docked (never mutates `<data>/players.json`).
pub const EFFECTIVE_FILE: &str = "/tmp/pocket-core.effective-players.json";
/// pocket-core's command FIFO: read the order again and seat everyone exactly by it (`Inputs::reorder`).
pub const COMMAND: &str = "players";

/// Runtime effective player order written to [`EFFECTIVE_FILE`] by pocket-ui.
/// Keeps `<data>/players.json` untouched on disk so a crash or hot-unplug always restores handheld order.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct EffectiveOrder {
    #[serde(default)]
    pub order: Vec<String>,
    /// True when docked with automatic external controller P1 promotion active.
    #[serde(default)]
    pub dock_prefer_external: bool,
    /// True when the user manually arranged seats on the Players page (exact seat positions).
    #[serde(default)]
    pub exact: bool,
}

impl EffectiveOrder {
    pub fn load_at(effective_path: &Path, data_dir: &Path) -> EffectiveOrder {
        if let Ok(bytes) = std::fs::read(effective_path) {
            if let Ok(eff) = serde_json::from_slice::<EffectiveOrder>(&bytes) {
                if !eff.order.is_empty() || eff.dock_prefer_external {
                    return eff;
                }
            }
        }
        EffectiveOrder { order: Order::load(data_dir).order, dock_prefer_external: false, exact: false }
    }

    pub fn load(data_dir: &Path) -> EffectiveOrder {
        Self::load_at(Path::new(EFFECTIVE_FILE), data_dir)
    }

    pub fn write_at(&self, path: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string(self).map_err(std::io::Error::other)?;
        crate::fsutil::write_atomic(path, format!("{json}\n").as_bytes())
    }

    pub fn write(&self) -> std::io::Result<()> {
        self.write_at(Path::new(EFFECTIVE_FILE))
    }

    pub fn clear_at(path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    pub fn clear() {
        Self::clear_at(Path::new(EFFECTIVE_FILE));
    }
}

struct WriterState {
    queue: VecDeque<(u64, EffectiveOrderJob)>,
    completed_gen: u64,
}

enum EffectiveOrderJob {
    DockAuto {
        data_dir: PathBuf,
        prefer_external: bool,
        notify: Option<Box<dyn FnOnce() + Send>>,
    },
    ManualDocked {
        data_dir: PathBuf,
        build_order: Box<dyn FnOnce(&[String]) -> Vec<String> + Send>,
        notify: Option<Box<dyn FnOnce() + Send>>,
    },
    ManualHandheld {
        data_dir: PathBuf,
        build_order: Box<dyn FnOnce(&[String]) -> Vec<String> + Send>,
        notify: Option<Box<dyn FnOnce() + Send>>,
    },
}

/// Serialized, generation-guarded background writer for [`EFFECTIVE_FILE`] and handheld `players.json`
/// updates. Rapid dock/undock transitions and manual Players-page assignments execute strictly in order
/// on one worker and re-check the latest generation before publishing, so an older dock thread can never
/// recreate the TV profile after an undock.
pub struct EffectiveOrderWriter {
    latest_gen: Arc<AtomicU64>,
    state: Arc<(Mutex<WriterState>, Condvar)>,
}

impl EffectiveOrderWriter {
    /// Process-wide serialized writer targeting [`EFFECTIVE_FILE`].
    pub fn global() -> &'static EffectiveOrderWriter {
        static GLOBAL: OnceLock<EffectiveOrderWriter> = OnceLock::new();
        GLOBAL.get_or_init(|| Self::for_path(PathBuf::from(EFFECTIVE_FILE)))
    }

    /// Creates a dedicated writer targeting `effective_path`.
    pub fn for_path(effective_path: PathBuf) -> EffectiveOrderWriter {
        Self::with_loader(effective_path, Arc::new(|dir: &Path| Order::load(dir).order))
    }

    fn with_loader(
        effective_path: PathBuf,
        load_base: Arc<dyn Fn(&Path) -> Vec<String> + Send + Sync>,
    ) -> EffectiveOrderWriter {
        let latest_gen = Arc::new(AtomicU64::new(0));
        let state = Arc::new((
            Mutex::new(WriterState { queue: VecDeque::new(), completed_gen: 0 }),
            Condvar::new(),
        ));
        let worker_gen = Arc::clone(&latest_gen);
        let worker_state = Arc::clone(&state);
        std::thread::Builder::new()
            .name("players-order".into())
            .spawn(move || Self::worker_loop(effective_path, worker_gen, worker_state, load_base))
            .expect("spawn players-order writer");
        EffectiveOrderWriter { latest_gen, state }
    }

    fn submit(&self, job: EffectiveOrderJob) -> u64 {
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        let gen = self.latest_gen.fetch_add(1, Ordering::SeqCst) + 1;
        st.queue.push_back((gen, job));
        cv.notify_all();
        gen
    }

    /// Queues an automatic dock/undock effective-order update.
    pub fn submit_dock_auto(
        &self,
        data_dir: PathBuf,
        prefer_external: bool,
        notify: Option<Box<dyn FnOnce() + Send>>,
    ) -> u64 {
        self.submit(EffectiveOrderJob::DockAuto { data_dir, prefer_external, notify })
    }

    /// Queues a manual Players-page seat assignment while docked (runtime-only, never mutates `players.json`).
    pub fn submit_manual_docked(
        &self,
        data_dir: PathBuf,
        build_order: impl FnOnce(&[String]) -> Vec<String> + Send + 'static,
        notify: Option<Box<dyn FnOnce() + Send>>,
    ) -> u64 {
        self.submit(EffectiveOrderJob::ManualDocked {
            data_dir,
            build_order: Box::new(build_order),
            notify,
        })
    }

    /// Queues a manual Players-page seat assignment in handheld mode (clears effective file and saves `players.json`).
    pub fn submit_manual_handheld(
        &self,
        data_dir: PathBuf,
        build_order: impl FnOnce(&[String]) -> Vec<String> + Send + 'static,
        notify: Option<Box<dyn FnOnce() + Send>>,
    ) -> u64 {
        self.submit(EffectiveOrderJob::ManualHandheld {
            data_dir,
            build_order: Box::new(build_order),
            notify,
        })
    }

    /// Blocks until every update submitted up to this call has finished processing.
    pub fn flush(&self) {
        let target = self.latest_gen.load(Ordering::SeqCst);
        let (lock, cv) = &*self.state;
        let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
        while st.completed_gen < target {
            st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn worker_loop(
        effective_path: PathBuf,
        latest_gen: Arc<AtomicU64>,
        state: Arc<(Mutex<WriterState>, Condvar)>,
        load_base: Arc<dyn Fn(&Path) -> Vec<String> + Send + Sync>,
    ) {
        loop {
            let (gen, job) = {
                let (lock, cv) = &*state;
                let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if let Some(item) = st.queue.pop_front() {
                        break item;
                    }
                    st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
                }
            };
            let is_current = || latest_gen.load(Ordering::SeqCst) == gen;
            match job {
                EffectiveOrderJob::DockAuto { data_dir, prefer_external, notify } => {
                    if is_current() {
                        if prefer_external {
                            let base = load_base(&data_dir);
                            if is_current() {
                                let eff = EffectiveOrder { order: base, dock_prefer_external: true, exact: false };
                                if let Err(e) = eff.write_at(&effective_path) {
                                    eprintln!("dock: can't write effective players order: {e}");
                                }
                            }
                        } else {
                            EffectiveOrder::clear_at(&effective_path);
                        }
                        if is_current() {
                            if let Some(f) = notify {
                                f();
                            }
                        }
                    }
                }
                EffectiveOrderJob::ManualDocked { data_dir, build_order, notify } => {
                    if is_current() {
                        let base = load_base(&data_dir);
                        if is_current() {
                            let manual = build_order(&base);
                            let eff = EffectiveOrder { order: manual, dock_prefer_external: false, exact: true };
                            if let Err(e) = eff.write_at(&effective_path) {
                                eprintln!("players: can't write effective order: {e}");
                            }
                        }
                        if is_current() {
                            if let Some(f) = notify {
                                f();
                            }
                        }
                    }
                }
                EffectiveOrderJob::ManualHandheld { data_dir, build_order, notify } => {
                    // Always persist the user's handheld order even if a dock transition follows immediately.
                    if let Err(e) = Order::update(&data_dir, |order| order.order = build_order(&order.order)) {
                        eprintln!("players: can't save the order: {e}");
                    }
                    if is_current() {
                        EffectiveOrder::clear_at(&effective_path);
                        if let Some(f) = notify {
                            f();
                        }
                    }
                }
            }
            let (lock, cv) = &*state;
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.completed_gen = gen;
            cv.notify_all();
        }
    }
}

/// Computes the effective player order for `connected` controllers given the saved `base` order and
/// whether Auto-Dock external P1 promotion (`dock_prefer_external`) is active.
///
/// Zero-Lockout invariant:
/// - When `!dock_prefer_external`: returns `base` unchanged (normal handheld behavior).
/// - When `dock_prefer_external` and NO external gamepad is connected: `BUILTIN` stays at Player 1
///   so the handheld controls can always operate menus and games.
/// - When `dock_prefer_external` and at least one external gamepad is connected: all connected
///   external gamepads move ahead of `BUILTIN` (preserving their remembered relative order), and
///   `BUILTIN` moves to the end after them.
pub fn effective_order(base: &[String], connected: &[Controller], dock_prefer_external: bool) -> Vec<String> {
    if !dock_prefer_external {
        return base.to_vec();
    }
    let externals: Vec<&Controller> = connected.iter().filter(|c| seatable(c) && !c.is_builtin()).collect();
    if externals.is_empty() {
        // Hard Zero-Lockout: never lock out the built-in controls when no external pad is connected.
        let mut out = Vec::with_capacity(base.len() + 1);
        out.push(crate::pad::BUILTIN.to_string());
        for k in base {
            if !k.is_empty() && k != crate::pad::BUILTIN && !out.contains(k) {
                out.push(k.clone());
            }
        }
        return out;
    }
    let mut out = Vec::with_capacity(externals.len() + base.len() + 1);
    // 1. Connected external gamepads that already have a remembered order, keeping their relative order.
    for k in base {
        if k != crate::pad::BUILTIN && externals.iter().any(|c| &c.key == k) && !out.contains(k) {
            out.push(k.clone());
        }
    }
    // 2. Any newly connected external gamepads in connection order.
    for c in &externals {
        if !out.contains(&c.key) {
            out.push(c.key.clone());
        }
    }
    // 3. Built-in controls move behind all external gamepads (never blocking P1, still usable).
    if connected.iter().any(Controller::is_builtin) || base.iter().any(|k| k == crate::pad::BUILTIN) {
        out.push(crate::pad::BUILTIN.to_string());
    }
    // 4. Preserve remaining absent non-builtin entries at the tail.
    for k in base {
        if !k.is_empty() && k != crate::pad::BUILTIN && !out.contains(k) {
            out.push(k.clone());
        }
    }
    out
}

/// OSD toast when an external controller becomes Player 1 in TV dock mode.
pub fn dock_p1_note(c: &Controller) -> String {
    format!("{} is now Player 1 (TV mode)", short_name(c))
}

/// `<data>/players.json`.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Order {
    #[serde(default)]
    pub order: Vec<String>,
}

impl Order {
    pub fn load(data_dir: &Path) -> Order {
        std::fs::read(data_dir.join(FILE)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// All UI writers share the load/edit/save transaction: hotplug cannot overwrite a
    /// Players-page choice made while its background write was waiting.
    pub fn update(data_dir: &Path, edit: impl FnOnce(&mut Order)) -> std::io::Result<()> {
        static WRITER: Mutex<()> = Mutex::new(());
        let _writer = WRITER.lock().unwrap_or_else(|p| p.into_inner());
        let mut order = Self::load(data_dir);
        let before = order.clone();
        edit(&mut order);
        if order != before || !data_dir.join(FILE).exists() { order.save(data_dir)?; }
        Ok(())
    }

    /// UI roster events are queued in arrival order, not as competing threads. A very short
    /// connect/disconnect must still reserve its place before a later controller is remembered.
    pub fn remember_async(data_dir: PathBuf, connected: Vec<Controller>) {
        type Roster = (PathBuf, Vec<Controller>);
        static WRITER: std::sync::OnceLock<std::sync::mpsc::Sender<Roster>> = std::sync::OnceLock::new();
        let tx = WRITER.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Roster>();
            std::thread::spawn(move || {
                for (dir, connected) in rx {
                    if let Err(e) = Self::remember(&dir, &connected) { eprintln!("players: cannot remember controllers: {e}"); }
                }
            });
            tx
        });
        let _ = tx.send((data_dir, connected));
    }

    /// Remember new identities without moving absent controllers out of their seats.
    pub fn remember(data_dir: &Path, connected: &[Controller]) -> std::io::Result<()> {
        Self::update(data_dir, |order| {
            if order.order.is_empty() { order.order.push(crate::pad::BUILTIN.into()); }
            for c in connected.iter().filter(|c| seatable(c)) {
                if !order.order.contains(&c.key) { order.order.push(c.key.clone()); }
            }
        })
    }

    /// A controller was forgotten (unpaired): it is no player any more, the ones after it move up. The Pocket stays.
    pub fn forget(data_dir: &Path, key: &str) -> std::io::Result<()> {
        if key == crate::pad::BUILTIN {
            return Ok(());
        }
        Self::update(data_dir, |order| order.order.retain(|k| k != key))
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        let json = serde_json::to_string(self).map_err(std::io::Error::other)?;
        crate::fsutil::write_atomic(&data_dir.join(FILE), format!("{json}\n").as_bytes())
    }
}

/// A controller can be a player: the Pocket, or a gamepad.
pub fn seatable(c: &Controller) -> bool {
    c.is_builtin() || c.gamepad
}

/// How `Seats::arrange` reads the order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// The start of a game: in order, gaps closed.
    Compact,
    /// The Players page's choice: everyone at the place given.
    Exact,
}

/// Who is which player in the running game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seats {
    seat: [Option<Controller>; MAX],
    /// The seat each controller had in this game, so one that drops out and comes back is the same player.
    had: Vec<(String, usize)>,
}

impl Seats {
    /// Everyone in `connected` (connection order) that can play, seated by `order`.
    pub fn arrange(order: &[String], connected: &[Controller], mode: Mode) -> Seats {
        let players: Vec<&Controller> = connected.iter().filter(|c| seatable(c)).collect();
        let mut s = Seats::default();
        let find = |k: &str| players.iter().find(|c| c.key == k).copied();
        let mut next = 0;
        for (i, key) in order.iter().enumerate() {
            let Some(c) = find(key).filter(|c| s.player_of(&c.key).is_none()) else { continue };
            let at = match mode {
                Mode::Exact if i < MAX => i,
                Mode::Exact => continue,
                Mode::Compact if next < MAX => next,
                Mode::Compact => break,
            };
            s.seat[at] = Some(c.clone());
            next += 1;
        }
        // The rest: the Pocket first, then in the order they connected.
        let mut rest: Vec<&Controller> = players.into_iter().filter(|c| s.player_of(&c.key).is_none()).collect();
        rest.sort_by_key(|c| !c.is_builtin());
        for c in rest {
            if let Some(free) = s.seat.iter().enumerate().position(|(i, c)| c.is_none() && (mode != Mode::Exact || order.get(i).is_none_or(String::is_empty))) {
                s.seat[free] = Some(c.clone());
            }
        }
        s.had = if mode == Mode::Exact { order.iter().take(MAX).enumerate().filter(|(_, k)| !k.is_empty()).map(|(i, k)| (k.clone(), i)).collect() } else { Vec::new() };
        for (i, c) in s.seat.iter().enumerate().filter_map(|(i, c)| c.as_ref().map(|c| (i, c))) {
            if !s.had.iter().any(|(k, _)| k == &c.key) { s.had.push((c.key.clone(), i)); }
        }
        s
    }

    /// A controller (re)connected during the game: its player, None when it can't play or all seats are taken.
    pub fn connect(&mut self, c: &Controller) -> Option<usize> {
        if !seatable(c) {
            return None;
        }
        if let Some(at) = self.player_of(&c.key) {
            // Known already; a device of it may have come later (the Pocket's pad after its keys).
            self.seat[at] = Some(c.clone());
            return Some(at);
        }
        let before = self.had.iter().find(|(k, _)| *k == c.key).map(|(_, i)| *i).filter(|i| self.seat[*i].is_none());
        let at = before.or_else(|| self.seat.iter().enumerate().position(|(i, c)| c.is_none() && !self.had.iter().any(|(_, at)| *at == i)))?;
        self.seat[at] = Some(c.clone());
        self.had.retain(|(k, _)| *k != c.key);
        self.had.push((c.key.clone(), at));
        Some(at)
    }

    /// A controller went away: the player it was; the seat stays empty.
    pub fn disconnect(&mut self, key: &str) -> Option<usize> {
        let at = self.player_of(key)?;
        self.seat[at] = None;
        Some(at)
    }

    /// 0-based player of a controller.
    pub fn player_of(&self, key: &str) -> Option<usize> {
        self.seat.iter().position(|c| c.as_ref().is_some_and(|c| c.key == key))
    }

    pub fn get(&self, player: usize) -> Option<&Controller> {
        self.seat.get(player).and_then(Option::as_ref)
    }

    /// The controller keys by player, as an order for `players.json` (`""`: nobody).
    pub fn keys(&self) -> Vec<String> {
        self.seat.iter().map(|c| c.as_ref().map_or(String::new(), |c| c.key.clone())).collect()
    }
}

/// What a controller is called on screen: "Pocket" for the built-in controls, else its own name without the maker
/// ("Sony Interactive Entertainment DualSense Wireless Controller" is "DualSense").
pub fn short_name(c: &Controller) -> String {
    if c.is_builtin() {
        return "Pocket".into();
    }
    let mut n = c.name.trim();
    for maker in ["Sony Interactive Entertainment ", "Sony Computer Entertainment ", "Microsoft ", "Nintendo ", "Nintendo Co., Ltd. "] {
        n = n.strip_prefix(maker).unwrap_or(n);
    }
    let n = n.strip_suffix(" Wireless Controller").filter(|s| !s.is_empty()).unwrap_or(n);
    if n.is_empty() { "Controller".into() } else { n.to_string() }
}

/// One seat as `SEATS_FILE` has it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Named {
    pub key: String,
    /// `short_name`.
    pub name: String,
}

/// `SEATS_FILE`: the seats of the running game, and controllers connected without a seat.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct SeatsView {
    pub seats: Vec<Option<Named>>,
    #[serde(default)]
    pub spare: Vec<Named>,
}

impl SeatsView {
    pub fn of(seats: &Seats, connected: &[Controller]) -> SeatsView {
        let named = |c: &Controller| Named { key: c.key.clone(), name: short_name(c) };
        SeatsView {
            seats: (0..MAX).map(|i| seats.get(i).map(named)).collect(),
            spare: connected.iter().filter(|c| seatable(c) && seats.player_of(&c.key).is_none()).map(named).collect(),
        }
    }

    pub fn read(path: &Path) -> Option<SeatsView> {
        let mut v: SeatsView = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        v.seats.resize(MAX, None);
        Some(v)
    }

    pub fn write(&self, path: &Path) {
        if let Ok(json) = serde_json::to_vec(self) {
            let _ = crate::fsutil::replace_file(path, &json);
        }
    }
}

/// The toast when a controller comes or goes during a game.
pub fn connected_note(c: &Controller, player: Option<usize>) -> String {
    match player {
        Some(p) => format!("{} connected (Player {})", short_name(c), p + 1),
        None => format!("{} connected (all 4 players full)", short_name(c)),
    }
}

pub fn disconnected_note(c: &Controller, player: usize) -> String {
    format!("{} disconnected (Player {})", short_name(c), player + 1)
}

/// Where a player's rumble goes (`rumble::set_targets`): the Pocket's motor, the controller's own, or nowhere.
fn rumble_target(c: Option<&Controller>) -> rumble::Target {
    match c {
        Some(c) if c.is_builtin() => rumble::Target::Motor,
        Some(c) if !c.node.is_empty() => rumble::Target::Node(c.node.clone()),
        _ => rumble::Target::None,
    }
}

/// pocket-core's input: every device through one `Mux`, each player's buttons and sticks from the controller in its
/// seat. The pad threads feed it (`feed`), the game thread reads one atomic per player and frame (`buttons`,
/// `sticks`); the lock is only taken by the pad threads and for the rare roster changes.
pub struct Inputs {
    inner: Mutex<Inner>,
    /// RetroPad bits of each player, before the Controls page's mapping.
    ports: [AtomicU16; MAX],
    /// Seats whose controller changed since the game last read them (clears per-player button latches).
    seat_changes: AtomicU8,
    sticks: [Sticks; MAX],
    /// Player 1's buttons pressed by the test command `press` (POCKET_CORE_TEST).
    injected: AtomicU16,
    notes_waiting: AtomicBool,
    /// The player the Pocket's own controls are (0-based; `MAX`: none), for Screen orientation, which turns only
    /// the controls that turn with the Pocket (`is_pocket`).
    pocket_seat: AtomicU8,
}

struct Inner {
    mux: Mux,
    seats: Seats,
    order: Vec<String>,
    /// True when Auto-Dock prefers external controllers for Player 1 (Zero-Lockout falls back to builtin).
    dock_prefer_external: bool,
    /// The first look at the devices is over (`arrange`): connections from now on are toasted.
    started: bool,
    /// The controllers as of the last roster change, to see who came and who went.
    known: Vec<Controller>,
    seated: [Option<Controller>; MAX],
    notes: Vec<String>,
    seats_file: Option<PathBuf>,
}

impl Inputs {
    /// `order` from `players.json`; `seats_file` is `SEATS_FILE` in pocket-core, None in tests.
    pub fn new(order: Vec<String>, seats_file: Option<PathBuf>) -> Inputs {
        Self::new_with_dock(order, false, seats_file)
    }

    /// Like [`Inputs::new`], with initial Auto-Dock external-P1 preference.
    pub fn new_with_dock(order: Vec<String>, dock_prefer_external: bool, seats_file: Option<PathBuf>) -> Inputs {
        Inputs {
            inner: Mutex::new(Inner { mux: Mux::default(), seats: Seats::default(), order, dock_prefer_external, started: false, known: Vec::new(), seated: Default::default(), notes: Vec::new(), seats_file }),
            ports: Default::default(),
            seat_changes: AtomicU8::new(0),
            sticks: Default::default(),
            injected: AtomicU16::new(0),
            notes_waiting: AtomicBool::new(false),
            pocket_seat: AtomicU8::new(0),
        }
    }

    /// Whether `player` plays with the Pocket's own controls (player 1 until the seats are known).
    pub fn is_pocket(&self, player: usize) -> bool {
        self.pocket_seat.load(Ordering::Relaxed) as usize == player
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// One event of one device (a pad thread). `merged` gets what changed for all controllers together: the HOME
    /// shortcuts listen to every controller.
    pub fn feed(&self, e: PadEvent, mut merged: impl FnMut(&PadEvent)) {
        let mut g = self.lock();
        let roster = matches!(e, PadEvent::Connected { .. } | PadEvent::Disconnected { .. });
        let source = match e {
            PadEvent::Button { source, .. } | PadEvent::Axis { source, .. } | PadEvent::Raw { source, .. } => Some(source),
            _ => None,
        };
        for m in g.mux.feed(e) {
            merged(&m);
        }
        if roster {
            self.roster_changed(&mut g);
        } else if let Some(p) = source.and_then(|s| g.seats.player_of(g.mux.key_of(s))) {
            self.store(&g, p);
        }
    }

    /// The first look at the devices is done: the connected controllers in the remembered order, gaps closed.
    pub fn arrange(&self) {
        let mut g = self.lock();
        let connected = g.mux.controllers();
        let eff = effective_order(&g.order, &connected, g.dock_prefer_external);
        g.seats = Seats::arrange(&eff, &connected, Mode::Compact);
        g.known = connected;
        g.started = true;
        self.seated(&mut g);
    }

    /// The Players page changed the order: everyone exactly where it says.
    pub fn reorder(&self, order: Vec<String>) {
        self.reorder_effective(EffectiveOrder { order, dock_prefer_external: false, exact: true });
    }

    /// Applies an [`EffectiveOrder`] live (from Auto-Dock transition or Players page).
    pub fn reorder_effective(&self, eff: EffectiveOrder) {
        let mut g = self.lock();
        let prev_p1 = g.seats.get(0).cloned();
        let connected = g.mux.controllers();
        g.dock_prefer_external = eff.dock_prefer_external;
        g.order = eff.order;
        let resolved = effective_order(&g.order, &connected, g.dock_prefer_external);
        let mode = if eff.exact && !eff.dock_prefer_external { Mode::Exact } else { Mode::Compact };
        g.seats = Seats::arrange(&resolved, &connected, mode);
        g.known = connected;
        if g.started && g.dock_prefer_external {
            if let Some(note) = g.seats.get(0).filter(|p1| !p1.is_builtin() && prev_p1.as_ref().map(|c| &c.key) != Some(&p1.key)).map(dock_p1_note) {
                g.notes.push(note);
                self.notes_waiting.store(true, Ordering::Relaxed);
            }
        }
        self.seated(&mut g);
    }

    fn roster_changed(&self, g: &mut Inner) {
        let now = g.mux.controllers();
        let started = g.started;
        if g.dock_prefer_external {
            let prev_p1 = g.seats.get(0).cloned();
            let eff = effective_order(&g.order, &now, true);
            let new_seats = Seats::arrange(&eff, &now, Mode::Compact);
            if started {
                for gone in g.known.iter().filter(|k| !now.iter().any(|c| c.key == k.key)) {
                    if let Some(p) = g.seats.player_of(&gone.key) {
                        g.notes.push(disconnected_note(gone, p));
                    }
                }
                for c in &now {
                    if !g.known.iter().any(|k| k.key == c.key) && seatable(c) {
                        let p = new_seats.player_of(&c.key);
                        if p == Some(0) && !c.is_builtin() && prev_p1.as_ref().map(|p| &p.key) != Some(&c.key) {
                            g.notes.push(dock_p1_note(c));
                        } else {
                            g.notes.push(connected_note(c, p));
                        }
                    }
                }
            }
            g.seats = new_seats;
            g.known = now;
            if !g.notes.is_empty() {
                self.notes_waiting.store(true, Ordering::Relaxed);
            }
            self.seated(g);
            return;
        }
        for c in &now {
            let was = g.known.iter().find(|k| k.key == c.key);
            if was == Some(c) {
                continue;
            }
            let player = g.seats.connect(c);
            if started && was.is_none() && seatable(c) {
                g.notes.push(connected_note(c, player));
            }
        }
        for gone in g.known.iter().filter(|k| !now.iter().any(|c| c.key == k.key)).cloned().collect::<Vec<_>>() {
            if let Some(p) = g.seats.disconnect(&gone.key) {
                if started {
                    g.notes.push(disconnected_note(&gone, p));
                }
            }
        }
        g.known = now;
        if !g.notes.is_empty() {
            self.notes_waiting.store(true, Ordering::Relaxed);
        }
        self.seated(g);
    }

    /// After the seats changed: every player's input again, the rumble targets, the file for the Players page.
    fn seated(&self, g: &mut Inner) {
        let pocket = (0..MAX).find(|p| g.seats.get(*p).is_some_and(Controller::is_builtin)).unwrap_or(MAX);
        self.pocket_seat.store(pocket as u8, Ordering::Relaxed);
        for p in 0..MAX {
            let controller = g.seats.get(p).cloned();
            let changed = g.seated[p] != controller;
            g.seated[p] = controller;
            self.store(g, p);
            if changed {
                // Publish after the new input, so a cleared latch cannot read the departed pad's press.
                self.seat_changes.fetch_or(1 << p, Ordering::Release);
            }
        }
        rumble::set_targets(std::array::from_fn(|p| rumble_target(g.seats.get(p))));
        if let Some(path) = &g.seats_file {
            SeatsView::of(&g.seats, &g.known).write(path);
        }
    }

    fn store(&self, g: &Inner, p: usize) {
        let (buttons, axes) = match g.seats.get(p) {
            Some(c) => (controls::retropad(g.mux.buttons_of(&c.key)), g.mux.axes_of(&c.key)),
            None => (0, [0.0; 6]),
        };
        self.ports[p].store(buttons, Ordering::Relaxed);
        for (a, v) in Axis::ALL.iter().zip(axes) {
            self.sticks[p].set(*a, v);
        }
    }

    /// Controllers that disconnected or changed seats since the last read. Even a reconnect between
    /// two frames releases the former controller's latch; unrelated players keep theirs.
    pub fn take_seat_changes(&self) -> u8 {
        self.seat_changes.swap(0, Ordering::AcqRel)
    }

    /// RetroPad bits a player holds (before the Controls mapping).
    pub fn buttons(&self, player: usize) -> u16 {
        let b = self.ports.get(player).map_or(0, |p| p.load(Ordering::Relaxed));
        if player == 0 { b | self.injected.load(Ordering::Relaxed) } else { b }
    }

    pub fn sticks(&self, player: usize) -> &Sticks {
        &self.sticks[player.min(MAX - 1)]
    }

    /// Test aid (`press` on the FIFO): player 1's `bits` down or up.
    pub fn inject(&self, bits: u16, down: bool) {
        if down {
            self.injected.fetch_or(bits, Ordering::Relaxed);
        } else {
            self.injected.fetch_and(!bits, Ordering::Relaxed);
        }
    }

    /// One player holds all of `mask` (SELECT + START to quit: one controller, not two players' buttons together).
    pub fn one_player_holds(&self, mask: u16) -> bool {
        (0..MAX).any(|p| self.buttons(p) & mask == mask)
    }

    /// Toasts for controllers that came or went (`connected_note`), once.
    pub fn take_notes(&self) -> Vec<String> {
        if !self.notes_waiting.swap(false, Ordering::Relaxed) {
            return Vec::new();
        }
        std::mem::take(&mut self.lock().notes)
    }

    pub fn seats(&self) -> Seats {
        self.lock().seats.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::libretro::joypad;
    use crate::pad::{Button, BUILTIN};
    use crate::testutil::TestDir;

    fn pad(key: &str) -> Controller {
        Controller { key: key.into(), name: "Sony Interactive Entertainment DualSense Wireless Controller".into(), gamepad: true, node: format!("/dev/input/{key}") }
    }

    fn keys(s: &Seats) -> Vec<String> {
        s.keys()
    }

    fn order(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_pocket_is_player_one_unless_a_controller_was_put_first() {
        let connected = [pad("bt:a"), Controller::builtin(), pad("bt:b")];
        assert_eq!(keys(&Seats::arrange(&[], &connected, Mode::Compact)), ["builtin", "bt:a", "bt:b", ""]);
        // Promoted on the Players page: the Bluetooth pad first (docked to a TV).
        assert_eq!(keys(&Seats::arrange(&order(&["bt:b", BUILTIN]), &connected, Mode::Compact)), ["bt:b", "builtin", "bt:a", ""]);
        // A player whose controller is off is skipped at the start; the Pocket still comes before the unnamed ones.
        assert_eq!(keys(&Seats::arrange(&order(&["bt:x", "bt:a"]), &connected, Mode::Compact)), ["bt:a", "builtin", "bt:b", ""]);
    }

    #[test]
    fn exact_seats_keep_gaps_and_only_gamepads_play() {
        let headset = Controller { gamepad: false, ..pad("bt:h") };
        let connected = [Controller::builtin(), headset, pad("bt:a")];
        let s = Seats::arrange(&order(&["builtin", "", "bt:a"]), &connected, Mode::Exact);
        assert_eq!(keys(&s), ["builtin", "", "bt:a", ""]);
        assert_eq!(s.player_of("bt:h"), None, "a headset's keys are no player");
        let five: Vec<Controller> = ["a", "b", "c", "d", "e"].iter().map(|k| pad(k)).collect();
        let s = Seats::arrange(&[], &five, Mode::Compact);
        assert_eq!(keys(&s), ["a", "b", "c", "d"], "four players");
    }

    /// 06.11., RG35XX Plus: an 8BitDo Lite 2 paired in D mode (then removed) and again in S mode, a new identity. The
    /// old one kept player 2 and the pad in hand became player 3.
    #[test]
    fn an_absent_controller_reserves_no_player_at_the_start() {
        let d = tempfile::tempdir().unwrap();
        Order::remember(d.path(), &[Controller::builtin(), pad("bt:d-mode")]).unwrap();
        Order::remember(d.path(), &[Controller::builtin(), pad("bt:s-mode")]).unwrap();
        let order = Order::load(d.path());
        assert_eq!(order.order, ["builtin", "bt:d-mode", "bt:s-mode"], "both identities are remembered");
        let input = Inputs::new(order.order.clone(), None);
        input.feed(PadEvent::Connected { source: 1, controller: Controller::builtin() }, |_| {});
        input.feed(PadEvent::Connected { source: 2, controller: pad("bt:s-mode") }, |_| {});
        input.arrange();
        assert_eq!(keys(&input.seats()), ["builtin", "bt:s-mode", "", ""], "the pad in hand is player 2");
        input.feed(PadEvent::Button { source: 2, button: Button::L2, pressed: true }, |_| {});
        assert_ne!(input.buttons(1) & (1 << 12), 0, "player 2 gets its L2");
        assert_eq!(input.buttons(0), 0);
        // The old identity turning up later in the game takes the next free player; nobody is renumbered.
        input.feed(PadEvent::Connected { source: 3, controller: pad("bt:d-mode") }, |_| {});
        assert_eq!(keys(&input.seats()), ["builtin", "bt:s-mode", "bt:d-mode", ""]);
        // A normal reconnect during the game keeps the player, even with another pad joining meanwhile.
        input.feed(PadEvent::Disconnected { source: 2 }, |_| {});
        input.feed(PadEvent::Connected { source: 4, controller: pad("bt:other") }, |_| {});
        input.feed(PadEvent::Connected { source: 5, controller: pad("bt:s-mode") }, |_| {});
        assert_eq!(keys(&input.seats()), ["builtin", "bt:s-mode", "bt:d-mode", "bt:other"]);
        // Forgotten on the Bluetooth page: out of the order; the Pocket can't be forgotten.
        Order::forget(d.path(), "bt:d-mode").unwrap();
        Order::forget(d.path(), BUILTIN).unwrap();
        assert_eq!(Order::load(d.path()).order, ["builtin", "bt:s-mode"]);
    }

    #[test]
    fn a_controller_that_comes_back_keeps_its_player_even_after_another_pad_joins() {
        let mut s = Seats::arrange(&[], &[Controller::builtin(), pad("bt:a"), pad("bt:b")], Mode::Compact);
        assert_eq!(s.disconnect("bt:a"), Some(1));
        assert_eq!(keys(&s), ["builtin", "", "bt:b", ""], "player 3 stays player 3");
        assert_eq!(s.connect(&pad("bt:a")), Some(1), "back as player 2");
        assert_eq!(s.disconnect("bt:a"), Some(1));
        assert_eq!(s.connect(&pad("bt:c")), Some(3), "a new pad cannot steal a disconnected pad's seat");
        assert_eq!(s.connect(&pad("bt:a")), Some(1), "its original seat was reserved");
        assert_eq!(s.connect(&pad("bt:d")), None, "all four taken");
        assert_eq!(s.connect(&pad("bt:c")), Some(3), "connecting again changes nothing");
        assert_eq!(s.disconnect("bt:zz"), None);
    }

    #[test]
    fn each_player_rumbles_their_own_controller() {
        assert_eq!(rumble_target(Some(&Controller::builtin())), rumble::Target::Motor);
        assert_eq!(rumble_target(Some(&pad("bt:a"))), rumble::Target::Node("/dev/input/bt:a".into()));
        assert_eq!(rumble_target(Some(&Controller { node: String::new(), ..pad("bt:b") })), rumble::Target::None);
        assert_eq!(rumble_target(None), rumble::Target::None);
    }

    #[test]
    fn short_names_drop_the_maker() {
        let named = |n: &str| short_name(&Controller { name: n.into(), ..pad("bt:x") });
        assert_eq!(named("Sony Interactive Entertainment DualSense Wireless Controller"), "DualSense");
        assert_eq!(named("Xbox Wireless Controller"), "Xbox");
        assert_eq!(named("Wireless Controller"), "Wireless Controller", "a DualShock 4 is called just that");
        assert_eq!(named("Pro Controller"), "Pro Controller");
        assert_eq!(named("8BitDo Ultimate 2C Wireless Controller"), "8BitDo Ultimate 2C");
        assert_eq!(named("  "), "Controller");
        assert_eq!(short_name(&Controller::builtin()), "Pocket");
    }

    /// Two controllers as pocket-core sees them: source 1 the Pocket's pad, source 2 a Bluetooth pad.
    fn two_players() -> Inputs {
        let i = Inputs::new(Vec::new(), None);
        i.feed(PadEvent::Connected { source: 1, controller: Controller { node: "/dev/input/event9".into(), ..Controller::builtin() } }, |_| {});
        i.feed(PadEvent::Connected { source: 2, controller: pad("bt:a") }, |_| {});
        i.arrange();
        i
    }

    fn button(source: usize, button: Button, pressed: bool) -> PadEvent {
        PadEvent::Button { source, button, pressed }
    }

    #[test]
    fn each_player_gets_only_their_own_controllers_buttons_and_sticks() {
        let i = two_players();
        i.feed(button(1, Button::East, true), |_| {});
        i.feed(button(2, Button::South, true), |_| {});
        i.feed(PadEvent::Axis { source: 2, axis: Axis::LeftX, value: -1.0 }, |_| {});
        assert_eq!(i.buttons(0), 1 << joypad::A);
        assert_eq!(i.buttons(1), 1 << joypad::B);
        assert_eq!(i.sticks(1).analog(true)[0], -32767);
        assert_eq!(i.sticks(0).analog(true)[0], 0);
        assert_eq!((i.buttons(2), i.buttons(3)), (0, 0));
        // The same button on both: each holds its own; one letting go leaves the other's down.
        i.feed(button(2, Button::East, true), |_| {});
        i.feed(button(2, Button::East, false), |_| {});
        assert_eq!(i.buttons(0), 1 << joypad::A);
        // Quitting takes SELECT + START on one controller.
        let quit = (1 << joypad::SELECT) | (1 << joypad::START);
        i.feed(button(1, Button::Select, true), |_| {});
        i.feed(button(2, Button::Start, true), |_| {});
        assert!(!i.one_player_holds(quit), "two players' buttons together are no quit");
        i.feed(button(1, Button::Start, true), |_| {});
        assert!(i.one_player_holds(quit));
    }

    #[test]
    fn a_controller_disconnecting_mid_press_lets_go_of_its_player_only_and_is_toasted() {
        let i = two_players();
        assert!(i.take_notes().is_empty(), "the controllers there at the start are not announced");
        i.feed(button(1, Button::Up, true), |_| {});
        i.feed(button(2, Button::Up, true), |_| {});
        i.feed(PadEvent::Axis { source: 2, axis: Axis::RightY, value: 0.9 }, |_| {});
        let mut merged = Vec::new();
        i.feed(PadEvent::Disconnected { source: 2 }, |e| merged.push(e.clone()));
        assert_eq!(i.buttons(0), 1 << joypad::UP, "player 1 still holds Up");
        assert_eq!((i.buttons(1), i.sticks(1).analog(true)[3]), (0, 0), "player 2 has let go");
        assert!(merged.iter().all(|e| !matches!(e, PadEvent::Button { button: Button::Up, .. })), "Up is still down for the shortcuts: {merged:?}");
        assert_eq!(i.take_notes(), ["DualSense disconnected (Player 2)"]);
        // Hotplug during the game: back as player 2, a new one as player 3.
        i.feed(PadEvent::Connected { source: 3, controller: pad("bt:a") }, |_| {});
        i.feed(PadEvent::Connected { source: 4, controller: pad("bt:b") }, |_| {});
        assert_eq!(i.take_notes(), ["DualSense connected (Player 2)", "DualSense connected (Player 3)"]);
        assert!(i.take_notes().is_empty());
        i.feed(button(4, Button::West, true), |_| {});
        assert_eq!(i.buttons(2), 1 << joypad::Y);
    }

    #[test]
    fn a_latched_button_is_released_when_its_controller_leaves_or_changes_player() {
        let i = two_players();
        i.take_seat_changes();
        let mut held = [controls::HoldToggle::default(); MAX];
        let chosen = Some(joypad::A as u8);
        for h in &mut held[..2] {
            h.apply(1 << joypad::A, chosen);
            h.apply(0, chosen);
        }
        i.feed(PadEvent::Disconnected { source: 2 }, |_| {});
        // Reconnect before the next frame: a zero raw input alone cannot tell that this happened.
        i.feed(PadEvent::Connected { source: 3, controller: pad("bt:a") }, |_| {});
        let changed = i.take_seat_changes();
        for (p, h) in held.iter_mut().enumerate() {
            if changed & (1 << p) != 0 { *h = Default::default(); }
        }
        assert_eq!(held[0].apply(0, chosen), 1 << joypad::A, "the other player keeps running");
        assert_eq!(held[1].apply(0, chosen), 0, "no button survives a disconnect");
        i.reorder(order(&["bt:a", "builtin"]));
        assert_eq!(i.take_seat_changes() & 3, 3, "both moved seats must release their former player");
        assert_eq!(i.take_seat_changes(), 0);
    }

    #[test]
    fn the_players_page_reseats_exactly_and_the_pocket_can_be_any_player() {
        let i = two_players();
        i.feed(button(1, Button::North, true), |_| {});
        i.reorder(order(&["bt:a", "builtin"]));
        assert_eq!(keys(&i.seats()), ["bt:a", "builtin", "", ""]);
        assert_eq!(i.buttons(1), 1 << joypad::X, "the Pocket's held button moved with it to player 2");
        assert_eq!(i.buttons(0), 0);
        i.inject(1 << joypad::START, true);
        assert_eq!(i.buttons(0), 1 << joypad::START, "test presses are player 1's");
        i.inject(1 << joypad::START, false);
        assert_eq!(i.buttons(0), 0);
    }

    #[test]
    fn the_pocket_is_known_by_its_seat_wherever_it_sits() {
        let i = Inputs::new(Vec::new(), None);
        assert!(i.is_pocket(0), "player 1 before the seats are known");
        let i = two_players();
        assert!(i.is_pocket(0) && !i.is_pocket(1));
        i.reorder(order(&["bt:a", "builtin"]));
        assert!(!i.is_pocket(0) && i.is_pocket(1), "a turned Pocket turns player 2's controls then");
        i.reorder(order(&["builtin", "bt:a"]));
        assert!(i.is_pocket(0));
    }

    #[test]
    fn the_seats_file_names_who_plays_and_who_waits() {
        let dir = TestDir::new("players");
        let path = dir.join("seats.json");
        let i = Inputs::new(order(&["bt:a"]), Some(path.clone()));
        i.feed(PadEvent::Connected { source: 1, controller: Controller::builtin() }, |_| {});
        i.feed(PadEvent::Connected { source: 2, controller: pad("bt:a") }, |_| {});
        i.arrange();
        let v = SeatsView::read(&path).unwrap();
        assert_eq!(v.seats.len(), MAX);
        assert_eq!(v.seats[0].as_ref().map(|n| n.name.as_str()), Some("DualSense"));
        assert_eq!(v.seats[1].as_ref().map(|n| n.key.as_str()), Some("builtin"));
        assert!(v.seats[2].is_none() && v.spare.is_empty());
        // The order file round-trips.
        let o = Order { order: order(&["bt:a", "", "builtin"]) };
        o.save(&dir).unwrap();
        assert_eq!(Order::load(&dir), o);
        assert_eq!(Order::load(&dir.join("missing")), Order::default());
    }

    #[test]
    fn autodock_promotes_external_pads_to_p1_with_hard_zero_lockout_fallback() {
        let base = order(&[BUILTIN, "bt:a", "bt:b"]);

        // 1. Docked with 0 external pads -> builtin MUST stay P1 (Zero-Lockout!).
        let none_ext = [Controller::builtin()];
        let eff0 = effective_order(&base, &none_ext, true);
        assert_eq!(keys(&Seats::arrange(&eff0, &none_ext, Mode::Compact)), ["builtin", "", "", ""]);

        // 2. Docked with 1 external pad -> external pad is P1, builtin is P2.
        let one_ext = [Controller::builtin(), pad("bt:a")];
        let eff1 = effective_order(&base, &one_ext, true);
        assert_eq!(keys(&Seats::arrange(&eff1, &one_ext, Mode::Compact)), ["bt:a", "builtin", "", ""]);

        // 3. Docked with 2 external pads -> bt:a = P1, bt:b = P2, builtin = P3.
        let two_ext = [Controller::builtin(), pad("bt:b"), pad("bt:a")];
        let eff2 = effective_order(&base, &two_ext, true);
        assert_eq!(keys(&Seats::arrange(&eff2, &two_ext, Mode::Compact)), ["bt:a", "bt:b", "builtin", ""]);

        // 4. Handheld (not docked) -> builtin stays P1 even with external pads connected.
        let eff_hh = effective_order(&base, &two_ext, false);
        assert_eq!(keys(&Seats::arrange(&eff_hh, &two_ext, Mode::Compact)), ["builtin", "bt:a", "bt:b", ""]);

        // 5. Non-gamepad BT headset does NOT displace builtin from P1 while docked.
        let headset = Controller { gamepad: false, ..pad("bt:headset") };
        let with_headset = [Controller::builtin(), headset];
        let eff_h = effective_order(&base, &with_headset, true);
        assert_eq!(keys(&Seats::arrange(&eff_h, &with_headset, Mode::Compact)), ["builtin", "", "", ""]);
    }

    #[test]
    fn autodock_live_hotplug_promotes_and_recovers_zero_lockout_in_running_game() {
        let dir = TestDir::new("players-dock-live");
        let saved = Order { order: order(&[BUILTIN]) };
        saved.save(&dir).unwrap();
        let eff_path = dir.join("effective-players.json");

        // Start docked with only built-in controls -> builtin = P1 (Zero-Lockout).
        let i = Inputs::new_with_dock(order(&[BUILTIN]), true, None);
        i.feed(PadEvent::Connected { source: 1, controller: Controller::builtin() }, |_| {});
        i.arrange();
        assert_eq!(keys(&i.seats()), ["builtin", "", "", ""]);
        assert!(i.is_pocket(0));

        // Player turns on DualSense mid-game while docked -> immediately promoted to P1!
        i.feed(PadEvent::Connected { source: 2, controller: pad("bt:a") }, |_| {});
        assert_eq!(keys(&i.seats()), ["bt:a", "builtin", "", ""]);
        assert!(i.is_pocket(1));
        assert_eq!(i.take_notes(), vec!["DualSense is now Player 1 (TV mode)".to_string()]);
        assert_ne!(i.take_seat_changes() & 0b11, 0, "seat change latched for P1 and P2");

        // DualSense battery dies mid-game -> builtin IMMEDIATELY recovers P1 (Zero-Lockout)!
        i.feed(PadEvent::Disconnected { source: 2 }, |_| {});
        assert_eq!(keys(&i.seats()), ["builtin", "", "", ""]);
        assert!(i.is_pocket(0));

        // Reconnect DualSense, then undock live via EffectiveOrder -> builtin returns to P1!
        i.feed(PadEvent::Connected { source: 3, controller: pad("bt:a") }, |_| {});
        assert_eq!(keys(&i.seats()), ["bt:a", "builtin", "", ""]);
        let eff_undock = EffectiveOrder { order: order(&[BUILTIN]), dock_prefer_external: false, exact: false };
        eff_undock.write_at(&eff_path).unwrap();
        let loaded = EffectiveOrder::load_at(&eff_path, &dir);
        i.reorder_effective(loaded);
        assert_eq!(keys(&i.seats()), ["builtin", "bt:a", "", ""]);
        assert!(i.is_pocket(0));

        // Clearing effective file falls back to untouched players.json on disk.
        EffectiveOrder::clear_at(&eff_path);
        assert_eq!(Order::load(&dir), saved, "players.json on disk stayed untouched");
        assert_eq!(EffectiveOrder::load_at(&eff_path, &dir).order, saved.order);
    }

    #[test]
    fn rapid_dock_then_undock_never_rewrites_stale_tv_profile() {
        let dir = TestDir::new("players-dock-race");
        let saved = Order { order: order(&[BUILTIN, "bt:a"]) };
        saved.save(&dir).unwrap();
        let eff_path = dir.join("effective-players.json");

        // Block the first DockAuto's Order::load so an undock arrives while the dock load is in flight.
        let gate = Arc::new((Mutex::new((false, false)), Condvar::new()));
        let gate_hook = Arc::clone(&gate);
        let writer = EffectiveOrderWriter::with_loader(
            eff_path.clone(),
            Arc::new(move |d: &Path| {
                let (lock, cv) = &*gate_hook;
                let mut st = lock.lock().unwrap();
                if !st.0 {
                    st.0 = true;
                    cv.notify_all();
                    while !st.1 {
                        st = cv.wait(st).unwrap();
                    }
                }
                Order::load(d).order
            }),
        );

        let notifications = Arc::new(Mutex::new(Vec::<&'static str>::new()));
        let n1 = Arc::clone(&notifications);
        let n2 = Arc::clone(&notifications);
        writer.submit_dock_auto(dir.to_path_buf(), true, Some(Box::new(move || n1.lock().unwrap().push("dock"))));

        // Wait until the dock job is actively inside load_base, then immediately undock.
        {
            let (lock, cv) = &*gate;
            let mut st = lock.lock().unwrap();
            while !st.0 {
                st = cv.wait(st).unwrap();
            }
            writer.submit_dock_auto(dir.to_path_buf(), false, Some(Box::new(move || n2.lock().unwrap().push("undock"))));
            st.1 = true;
            cv.notify_all();
        }

        writer.flush();

        assert!(!eff_path.exists(), "stale dock job must not leave effective TV file after undock");
        let loaded = EffectiveOrder::load_at(&eff_path, &dir);
        assert!(!loaded.dock_prefer_external, "loaded order after undock must not have TV profile");
        assert_eq!(loaded.order, saved.order);
        assert_eq!(*notifications.lock().unwrap(), vec!["undock"], "stale dock must not notify pocket-core");

        // Manual handheld update followed immediately by dock keeps the saved handheld order AND publishes TV profile.
        let n3 = Arc::clone(&notifications);
        let n4 = Arc::clone(&notifications);
        writer.submit_manual_handheld(
            dir.to_path_buf(),
            |_base| vec!["bt:b".into(), BUILTIN.into()],
            Some(Box::new(move || n3.lock().unwrap().push("manual-hh"))),
        );
        writer.submit_dock_auto(dir.to_path_buf(), true, Some(Box::new(move || n4.lock().unwrap().push("dock-2"))));
        writer.flush();

        assert_eq!(Order::load(&dir).order, vec!["bt:b".to_string(), BUILTIN.to_string()]);
        let after_dock = EffectiveOrder::load_at(&eff_path, &dir);
        assert!(after_dock.dock_prefer_external);
        assert_eq!(after_dock.order, vec!["bt:b".to_string(), BUILTIN.to_string()]);
    }
}
