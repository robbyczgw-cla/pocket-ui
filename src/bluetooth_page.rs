//! Settings > Bluetooth: the state of the page and what a press on it asks for. The App turns an `Action` into work
//! on a thread (`bluetooth::spawn`) and reports back with an `Event`; painting is in the binary (`app_bluetooth.rs`).
//! Nothing here touches the system, so every path is a plain test.
//!
//! The list: the switch, "Search for devices", then the devices BlueZ knows. Controllers come first (paired
//! ones before found ones), then other paired devices, then other found ones. Found devices without a name
//! (phones, watches and beacons nearby send nameless adverts all the time) are not shown; their number is.
//! Under each paired headphone or speaker sits its "Low latency" switch (`bt_latency`), where PipeWire runs.
//!
//! The pause menu has the same page with paired devices only (`BluetoothPage::in_game`, Options › Bluetooth): the
//! switch, then every paired device with A to connect or disconnect it. No search, no forgetting, no Low latency rows:
//! pairing something new stays in Settings › Connections › Bluetooth, and the page says so when nothing is paired.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::bluetooth::{is_not_ready, Device, Kind, Step, SEARCH_SECS};
use crate::bt_latency::{codec_word, Choices, Outcome};
use crate::pad::Button;

/// How long the page says "Starting Bluetooth" for a not-ready adapter (e.g. UART HCI firmware loading after reboot
/// or Bluetooth toggle) before it says it is still waiting for the chip.
pub const STARTUP_GRACE: Duration = Duration::from_secs(30);
/// How long every not-ready answer stays a calm wait (slow UART chips like RTL8821CS take 2-3 minutes after reboot).
/// After that the page says it did not get ready and offers Search as the way to try again. Polling still continues
/// and recovers automatically whenever the adapter answers.
pub const RECOVERY_WINDOW: Duration = Duration::from_secs(180);

/// Numbers every piece of work a page starts (`BluetoothPage::op`), across all pages of the run: a result that comes
/// back after its page was left and opened again never carries the number the new page waits for.
static NEXT_OP: AtomicU64 = AtomicU64::new(1);

fn next_op() -> u64 {
    NEXT_OP.fetch_add(1, Ordering::Relaxed)
}

/// Where a not-ready adapter stands within `RECOVERY_WINDOW`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Recovery {
    /// The first `STARTUP_GRACE`.
    #[default]
    Starting,
    /// Up to `RECOVERY_WINDOW`.
    Waiting,
    /// Past `RECOVERY_WINDOW`: Search tries again.
    GaveUp,
}

/// What the page knows of Bluetooth from its last look.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The service runs (`systemctl is-active bluetooth`, as the quick settings read it); `None`: no Bluetooth.
    pub on: Option<bool>,
    /// What BlueZ lists, its stored pairings included: they can show while the adapter is still starting.
    pub devices: Vec<Device>,
    /// Why the adapter is not usable while Bluetooth is on (bluetoothctl did not answer, or the adapter did not
    /// confirm it is powered). `devices` may still hold BlueZ's stored list beside it.
    pub error: Option<String>,
}

impl Snapshot {
    /// Bluetooth is on and the adapter confirmed it is usable: the poller stops switching it on.
    pub fn confirmed(&self) -> bool {
        self.on == Some(true) && self.error.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Row {
    /// Bluetooth on or off: the quick settings' switch.
    Switch,
    /// Looks for devices for 15 s; A again stops.
    Search,
    /// A device of `BluetoothPage::shown`.
    Device(usize),
    /// The Low latency switch of the paired audio device `shown[i]`, right below it.
    LowLatency(usize),
}

/// Work under way, and what it is about.
#[derive(Clone, Debug, PartialEq)]
pub enum Busy {
    Switching(bool),
    /// Pairing, trusting and connecting one device; `Step` says which part.
    Pairing {
        address: String,
        step: Step,
    },
    Connecting(String),
    Disconnecting(String),
    Forgetting(String),
}

impl Busy {
    pub fn address(&self) -> Option<&str> {
        match self {
            Busy::Switching(_) => None,
            Busy::Pairing { address, .. } | Busy::Connecting(address) | Busy::Disconnecting(address) | Busy::Forgetting(address) => Some(address),
        }
    }
}

/// What a press asks the App to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    SetEnabled(bool),
    /// Look for devices; switch Bluetooth on first when it is off.
    Search {
        switch_on: bool,
    },
    /// Stop the search under way (the page has already set `scan_stop`).
    StopSearch,
    /// Pair, trust and connect.
    Pair(String),
    Connect(String),
    Disconnect(String),
    Forget(String),
    /// Keep the device's Low latency choice and apply it when it is connected.
    SetLowLatency {
        address: String,
        on: bool,
    },
}

/// News for the page from its threads.
#[derive(Debug)]
pub enum Event {
    Poll(Snapshot),
    Switched {
        on: bool,
        result: Result<(), String>,
    },
    SearchDone(Result<(), String>),
    /// A pairing moved on to its next step.
    Progress {
        address: String,
        step: Step,
    },
    Paired {
        address: String,
        result: Result<(), String>,
    },
    Connected {
        address: String,
        connected: bool,
        result: Result<(), String>,
    },
    Forgotten {
        address: String,
        result: Result<(), String>,
    },
    /// A Low latency choice was kept and applied as far as it could be.
    LowLatencySet {
        address: String,
        on: bool,
        result: Result<Outcome, String>,
    },
    /// `event` from the work numbered `op` (`BluetoothPage::op_for`). Only work this page still waits for is believed:
    /// a late result of an earlier page (left with B and opened again) or of earlier work never ends what runs now.
    From {
        op: u64,
        event: Box<Event>,
    },
}

impl Event {
    /// What happened, without the number of the work it came from.
    pub fn inner(&self) -> &Event {
        match self {
            Event::From { event, .. } => event.inner(),
            e => e,
        }
    }
}

pub struct BluetoothPage {
    pub sel: usize,
    pub snap: Option<Snapshot>,
    /// The devices in the list, in their order.
    pub shown: Vec<Device>,
    /// Found devices without a name, left out of the list.
    pub hidden: usize,
    pub busy: Option<Busy>,
    /// A search runs, since then.
    pub searching: Option<Instant>,
    pub error: Option<String>,
    /// A line of good news ("Connected. It reconnects by itself after sleep.").
    pub notice: Option<String>,
    /// X was pressed on this paired device: X again forgets it.
    pub confirm_forget: Option<String>,
    /// Ends the running search when set; a new one for each search.
    pub scan_stop: Arc<AtomicBool>,
    /// Stops the poller thread when the page closes.
    pub alive: Arc<AtomicBool>,
    /// The Low latency choices, where the system can switch Bluetooth codecs (PipeWire); `None` hides the rows.
    pub latency: Option<Choices>,
    /// A poll that was already under way when something changed still tells the old state: not believed.
    skip_polls: u8,
    /// When the page first saw Bluetooth on with a not-ready adapter (still booting / bringing up hci0).
    starting_since: Option<Instant>,
    /// How far `RECOVERY_WINDOW` has gone; back to `Starting` as soon as a poll succeeds.
    recovery: Recovery,
    /// True when `error` came from a transient not-ready state (cleared automatically once the adapter recovers).
    error_transient: bool,
    /// The pause menu's page (`in_game`): the switch and paired devices only.
    pub paired_only: bool,
    /// The number of the work `busy` waits for; 0 for none.
    op: u64,
    /// The number of the search under way (`searching`); 0 for none.
    search_op: u64,
}

impl Drop for BluetoothPage {
    /// However the page goes (B, HOME, a new page), its poller and search end with it.
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Relaxed);
        self.scan_stop.store(true, Ordering::Relaxed);
    }
}

impl Default for BluetoothPage {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a device goes in the list: controllers first, paired before found, named before nameless, then by name.
fn order(d: &Device) -> (bool, bool, bool, String) {
    (!d.is_gamepad(), !d.paired, d.name.is_none(), d.label().to_lowercase())
}

impl BluetoothPage {
    pub fn new() -> BluetoothPage {
        BluetoothPage {
            sel: 0,
            snap: None,
            shown: Vec::new(),
            hidden: 0,
            busy: None,
            searching: None,
            error: None,
            notice: None,
            confirm_forget: None,
            scan_stop: Arc::new(AtomicBool::new(false)),
            alive: Arc::new(AtomicBool::new(true)),
            latency: None,
            skip_polls: 0,
            starting_since: None,
            recovery: Recovery::Starting,
            error_transient: false,
            paired_only: false,
            op: 0,
            search_op: 0,
        }
    }

    /// The pause menu's page: the switch, then the paired devices, each connected or disconnected with A.
    pub fn in_game() -> BluetoothPage {
        let mut page = BluetoothPage::new();
        page.paired_only = true;
        page
    }

    /// Bluetooth is on and the last look said the adapter is not ready (whatever the stored list shows).
    fn not_ready(&self) -> bool {
        self.on() && self.snap.as_ref().and_then(|s| s.error.as_deref()).is_some_and(is_not_ready)
    }

    /// True while Bluetooth is enabled and the HCI adapter / bluetoothd is still starting within `STARTUP_GRACE`.
    pub fn is_starting(&self) -> bool {
        self.not_ready() && self.starting_since.is_some() && self.recovery == Recovery::Starting
    }

    /// True after `STARTUP_GRACE` and within `RECOVERY_WINDOW` while the adapter is still not ready (for example a
    /// slow UART chip like RTL8821CS taking 2-3 minutes to finish firmware loading after reboot). Polling keeps
    /// running and switches automatically to a usable list as soon as the adapter is ready.
    pub fn waiting_for_adapter(&self) -> bool {
        self.not_ready() && self.recovery == Recovery::Waiting
    }

    /// True once `RECOVERY_WINDOW` passed and the adapter is still not ready: Search tries again.
    pub fn gave_up(&self) -> bool {
        self.not_ready() && self.recovery == Recovery::GaveUp
    }

    /// The calm wait starts over (Bluetooth switched on, or Search after it gave up).
    fn restart_recovery(&mut self, now: Instant) {
        self.starting_since = Some(now);
        self.recovery = Recovery::Starting;
    }

    fn end_recovery(&mut self) {
        self.starting_since = None;
        self.recovery = Recovery::Starting;
    }

    /// Switched on as far as the user can tell: the service runs.
    pub fn on(&self) -> bool {
        self.snap.as_ref().and_then(|s| s.on) == Some(true)
    }

    pub fn rows(&self) -> Vec<Row> {
        if self.paired_only {
            return std::iter::once(Row::Switch).chain((0..self.shown.len()).map(Row::Device)).collect();
        }
        let mut rows = vec![Row::Switch, Row::Search];
        for (i, d) in self.shown.iter().enumerate() {
            rows.push(Row::Device(i));
            if self.has_low_latency(d) {
                rows.push(Row::LowLatency(i));
            }
        }
        rows
    }

    /// Paired headphones and speakers get the Low latency switch; controllers never (`Kind` puts them first).
    fn has_low_latency(&self, d: &Device) -> bool {
        self.latency.is_some() && d.paired && d.kind() == Kind::Audio
    }

    /// Low latency of the device at `address`: on unless switched off.
    pub fn low_latency(&self, address: &str) -> bool {
        self.latency.as_ref().is_none_or(|c| c.low_latency(address))
    }

    /// Puts the selection on `row` when the list has it.
    pub fn select(&mut self, row: Row) {
        if let Some(i) = self.rows().iter().position(|r| *r == row) {
            self.sel = i;
        }
    }

    pub fn row(&self) -> Row {
        let rows = self.rows();
        rows[self.sel.min(rows.len() - 1)]
    }

    pub fn device(&self, row: Row) -> Option<&Device> {
        match row {
            Row::Device(i) => self.shown.get(i),
            _ => None,
        }
    }

    fn selected_address(&self) -> Option<String> {
        self.device(self.row()).map(|d| d.address.clone())
    }

    /// The device a row is about: its own row and its Low latency row.
    pub fn owner(&self, row: Row) -> Option<&Device> {
        match row {
            Row::Device(i) | Row::LowLatency(i) => self.shown.get(i),
            _ => None,
        }
    }

    /// Puts the devices of the snapshot in order, keeping the selection on the same device.
    fn rebuild(&mut self) {
        let on_switch = matches!(self.row(), Row::LowLatency(_));
        let keep = self.owner(self.row()).map(|d| d.address.clone());
        let devices = self.snap.as_ref().filter(|s| s.on == Some(true)).map(|s| s.devices.clone()).unwrap_or_default();
        let paired_only = self.paired_only;
        let (shown, hidden): (Vec<Device>, Vec<Device>) =
            devices.into_iter().partition(|d| if paired_only { d.paired } else { d.name.is_some() || d.paired || d.is_gamepad() });
        self.shown = shown;
        self.shown.sort_by_key(order);
        self.hidden = hidden.len();
        if let Some(addr) = keep {
            if let Some(i) = self.shown.iter().position(|d| d.address == addr) {
                self.select(Row::Device(i));
                if on_switch {
                    self.select(Row::LowLatency(i));
                }
            }
        }
        self.sel = self.sel.min(self.rows().len() - 1);
        if self
            .confirm_forget
            .as_ref()
            .is_some_and(|a| !self.shown.iter().any(|d| d.address == *a && d.paired))
        {
            self.confirm_forget = None;
        }
    }

    /// Changes the device at `address` in the snapshot as the work that ended says, without waiting for a poll.
    fn update(&mut self, address: &str, f: impl FnOnce(&mut Device)) {
        if let Some(d) = self.snap.as_mut().and_then(|s| s.devices.iter_mut().find(|d| d.address == address)) {
            f(d);
        }
        self.skip_polls = 1;
        self.rebuild();
    }

    fn name_of(&self, address: &str) -> String {
        self.snap
            .as_ref()
            .and_then(|s| s.devices.iter().find(|d| d.address == address))
            .map_or_else(|| address.to_string(), |d| d.label().to_string())
    }

    fn stop_search(&mut self) {
        self.scan_stop.store(true, Ordering::Relaxed);
        self.searching = None;
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        if self.confirm_forget.is_some() {
            if b == Button::North {
                if let Some(addr) = self.confirm_forget.take().filter(|a| self.selected_address().as_ref() == Some(a)) {
                    self.error = None;
                    self.notice = None;
                    self.busy = Some(Busy::Forgetting(addr.clone()));
                    self.op = next_op();
                    return Action::Forget(addr);
                }
                return Action::Nothing;
            }
            // Any other button takes the question back; B only that.
            self.confirm_forget = None;
            if b == cancel {
                return Action::Nothing;
            }
        }
        let n = self.rows().len();
        if b == Button::Up {
            self.sel = (self.sel + n - 1) % n;
        } else if b == Button::Down {
            self.sel = (self.sel + 1) % n;
        } else if b == cancel {
            self.alive.store(false, Ordering::Relaxed);
            self.stop_search();
            return Action::Close;
        } else if b == confirm {
            return self.activate();
        } else if matches!(b, Button::Left | Button::Right) && self.row() == Row::Switch && (b == Button::Right) != self.on() {
            // The switch takes Left (off) and Right (on) as every switch does (0.5.1); a held key repeats, so only
            // the way it isn't yet.
            return self.activate();
        } else if let (Button::Left | Button::Right, Row::LowLatency(i)) = (b, self.row()) {
            if self.shown.get(i).is_some_and(|d| (b == Button::Right) != self.low_latency(&d.address)) {
                return self.activate();
            }
        } else if b == Button::North && !self.paired_only {
            // X on a paired device asks whether to forget it.
            if let Some(d) = self.device(self.row()).filter(|d| d.paired && self.busy.is_none()) {
                self.confirm_forget = Some(d.address.clone());
            }
        }
        Action::Nothing
    }

    fn activate(&mut self) -> Action {
        if self.busy.is_some() || (self.paired_only && self.in_game_action().is_none()) {
            return Action::Nothing;
        }
        self.error = None;
        self.error_transient = false;
        self.notice = None;
        match self.row() {
            Row::Switch => {
                let on = !self.on();
                if !on {
                    self.stop_search();
                }
                self.busy = Some(Busy::Switching(on));
                self.op = next_op();
                Action::SetEnabled(on)
            }
            Row::Search if self.searching.is_some() => {
                self.stop_search();
                Action::StopSearch
            }
            Row::Search => {
                if self.gave_up() {
                    self.restart_recovery(Instant::now());
                }
                let switch_on = !self.on();
                self.search_op = next_op();
                if switch_on {
                    self.busy = Some(Busy::Switching(true));
                    self.op = self.search_op;
                }
                self.scan_stop = Arc::new(AtomicBool::new(false));
                self.searching = Some(Instant::now());
                Action::Search { switch_on }
            }
            Row::LowLatency(i) => {
                let Some(d) = self.shown.get(i).cloned() else { return Action::Nothing };
                let on = !self.low_latency(&d.address);
                if let Some(c) = self.latency.as_mut() {
                    c.set(&d.address, on);
                }
                Action::SetLowLatency { address: d.address, on }
            }
            Row::Device(i) => {
                let Some(d) = self.shown.get(i).cloned() else { return Action::Nothing };
                if !d.paired {
                    // Discovery gets in the way of pairing: the search stops first.
                    self.stop_search();
                    self.busy = Some(Busy::Pairing {
                        address: d.address.clone(),
                        step: Step::Pairing,
                    });
                    self.op = next_op();
                    Action::Pair(d.address)
                } else if d.connected {
                    self.busy = Some(Busy::Disconnecting(d.address.clone()));
                    self.op = next_op();
                    Action::Disconnect(d.address)
                } else {
                    self.stop_search();
                    self.busy = Some(Busy::Connecting(d.address.clone()));
                    self.op = next_op();
                    Action::Connect(d.address)
                }
            }
        }
    }

    pub fn label(&self, row: Row) -> String {
        match row {
            Row::Switch => "Bluetooth".into(),
            Row::Search if self.searching.is_some() => "Stop searching".into(),
            Row::Search => "Search for devices".into(),
            Row::Device(i) => self.shown.get(i).map(|d| d.label().to_string()).unwrap_or_default(),
            Row::LowLatency(_) => "Low latency".into(),
        }
    }

    /// The value at the right of a row.
    pub fn value(&self, row: Row) -> String {
        match row {
            Row::Switch => match (&self.busy, &self.snap) {
                (Some(Busy::Switching(true)), _) => "Turning on".into(),
                (Some(Busy::Switching(false)), _) => "Turning off".into(),
                (_, None) => String::new(),
                (_, Some(s)) if s.on.is_none() => "Not available".into(),
                (_, Some(_)) if self.on() => "On".into(),
                _ => "Off".into(),
            },
            Row::Search => match self.searching {
                Some(since) => format!("{} s", SEARCH_SECS.saturating_sub(since.elapsed().as_secs()).max(1)),
                None => String::new(),
            },
            Row::LowLatency(i) => match self.shown.get(i) {
                Some(d) if self.low_latency(&d.address) => "On".into(),
                Some(_) => "Off".into(),
                None => String::new(),
            },
            Row::Device(i) => {
                let Some(d) = self.shown.get(i) else { return String::new() };
                match &self.busy {
                    Some(Busy::Pairing { address, step }) if *address == d.address => match step {
                        Step::Looking => "Looking".into(),
                        // "Trusting" is bluetoothctl's word; the player sees one word for the whole pairing.
                        Step::Trusting => "Pairing".into(),
                        Step::Connecting => "Connecting".into(),
                        _ => "Pairing".into(),
                    },
                    Some(Busy::Connecting(a)) if *a == d.address => "Connecting".into(),
                    Some(Busy::Disconnecting(a)) if *a == d.address => "Disconnecting".into(),
                    Some(Busy::Forgetting(a)) if *a == d.address => "Forgetting".into(),
                    _ if d.connected => "Connected".into(),
                    _ if d.paired => "Paired".into(),
                    _ => d.kind().word().into(),
                }
            }
        }
    }

    /// The line beside the hints for the selected row.
    pub fn describe(&self, row: Row) -> String {
        if self.paired_only {
            return self.describe_in_game(row);
        }
        match row {
            Row::Switch => "Mirrors the toggle in Quick settings.".into(),
            Row::Search if self.searching.is_some() => "A stops the search.".into(),
            Row::Search => format!("Looks for devices in pairing mode for {SEARCH_SECS} seconds."),
            Row::LowLatency(_) => "On: quicker sound for games. Off: best quality for music.".into(),
            Row::Device(i) => {
                let Some(d) = self.shown.get(i) else { return String::new() };
                if self.confirm_forget.as_deref() == Some(d.address.as_str()) {
                    "X again forgets it. B keeps it.".into()
                } else if !d.paired {
                    "A pairs it and connects it.".into()
                } else if d.connected {
                    "A disconnects it. X forgets it.".into()
                } else {
                    "A connects it. X forgets it.".into()
                }
            }
        }
    }

    /// The pause menu's lines: what A does on a device; on the switch, also where new devices are paired.
    fn describe_in_game(&self, row: Row) -> String {
        // Before the first look, on a handheld without Bluetooth, and while work runs, A does nothing: no line about it.
        if self.in_game_action().is_none() {
            return String::new();
        }
        let line = match row {
            Row::Device(i) => match self.shown.get(i) {
                Some(d) if d.connected && d.kind() == Kind::Audio => "A disconnects it. The sound goes back to the speaker.",
                Some(d) if d.kind() == Kind::Audio => "A connects it. The game's sound moves to it.",
                Some(d) if d.connected => "A disconnects it.",
                Some(_) => "A connects it. Turn it on first.",
                None => "",
            },
            _ if !self.on() => "Bluetooth is off. A turns it on.\nPair new headphones or controllers in Settings \u{203a} Connections \u{203a} Bluetooth.",
            _ if self.shown.is_empty() => "Pair headphones or a controller in Settings \u{203a} Connections \u{203a} Bluetooth first.",
            _ => "A turns Bluetooth off.\nPair new headphones or controllers in Settings \u{203a} Connections \u{203a} Bluetooth.",
        };
        line.to_string()
    }

    /// The pause menu's line in place of the devices while there are none to show: still looking, the adapter starting,
    /// or nothing paired. None while devices show or Bluetooth is off (the switch says Off).
    pub fn in_game_note(&self) -> Option<&'static str> {
        let snap = self.snap.as_ref()?;
        if snap.on.is_none() {
            return Some("Bluetooth is not available");
        }
        if !self.on() || !self.shown.is_empty() {
            return None;
        }
        Some(if self.gave_up() {
            "Bluetooth did not start"
        } else if self.is_starting() || self.waiting_for_adapter() {
            "Bluetooth is starting"
        } else {
            "No paired devices yet"
        })
    }

    /// What A does on the selected row of the pause menu's page; None while work runs (A waits for it).
    pub fn in_game_action(&self) -> Option<&'static str> {
        if self.busy.is_some() || self.snap.as_ref().is_none_or(|s| s.on.is_none()) {
            return None;
        }
        Some(match self.row() {
            Row::Switch if self.on() => "Turn off",
            Row::Switch => "Turn on",
            Row::Device(i) if self.shown.get(i).is_some_and(|d| d.connected) => "Disconnect",
            Row::Device(_) => "Connect",
            _ => return None,
        })
    }

    /// The hint for A on the selected row.
    pub fn a_hint(&self) -> &'static str {
        match self.row() {
            Row::Switch => "Switch",
            Row::Search if self.searching.is_some() => "Stop",
            Row::Search => "Search",
            Row::LowLatency(_) => "Switch",
            Row::Device(i) => match self.shown.get(i) {
                Some(d) if !d.paired => "Pair",
                Some(d) if d.connected => "Disconnect",
                _ => "Connect",
            },
        }
    }

    /// X forgets the selected device: it is paired and nothing else runs.
    pub fn can_forget(&self) -> bool {
        self.busy.is_none() && self.device(self.row()).is_some_and(|d| d.paired)
    }

    pub fn event(&mut self, e: Event) {
        self.event_at(e, Instant::now());
    }

    /// The number of the work `action` (just returned by `press`) starts, for its events (`Event::From`).
    pub fn op_for(&self, action: &Action) -> u64 {
        match action {
            Action::Search { .. } => self.search_op,
            _ => self.op,
        }
    }

    pub fn event_at(&mut self, e: Event, now: Instant) {
        match e {
            Event::From { op, event } => {
                if op != 0 && (op == self.op || op == self.search_op) {
                    self.event_at(*event, now);
                }
            }
            Event::Poll(_) if self.skip_polls > 0 => self.skip_polls -= 1,
            Event::Poll(snap) => {
                if snap.on == Some(false) && !matches!(self.busy, Some(Busy::Switching(true))) {
                    // Switched off elsewhere (the quick settings, a deep sleep): no search can run.
                    self.searching = None;
                }
                if snap.on == Some(true) {
                    if snap.error.as_deref().is_some_and(is_not_ready) {
                        let waited = now.saturating_duration_since(*self.starting_since.get_or_insert(now));
                        self.recovery = if waited < STARTUP_GRACE {
                            Recovery::Starting
                        } else if waited < RECOVERY_WINDOW {
                            Recovery::Waiting
                        } else {
                            Recovery::GaveUp
                        };
                    } else if snap.error.is_none() {
                        self.end_recovery();
                        if self.error_transient {
                            self.error = None;
                            self.error_transient = false;
                        }
                    }
                } else {
                    self.end_recovery();
                }
                self.snap = Some(snap);
                self.rebuild();
            }
            Event::Switched { on, result } => {
                if matches!(self.busy, Some(Busy::Switching(_))) {
                    self.busy = None;
                }
                match result {
                    Ok(()) => {
                        let snap = self.snap.get_or_insert_with(Snapshot::default);
                        snap.on = Some(on);
                        snap.error = None;
                        self.error = None;
                        self.error_transient = false;
                        if on {
                            self.restart_recovery(now);
                        } else {
                            snap.devices.clear();
                            self.searching = None;
                            self.end_recovery();
                        }
                        self.skip_polls = 1;
                        self.rebuild();
                    }
                    Err(msg) => {
                        self.error = Some(msg);
                        self.error_transient = false;
                        self.searching = None;
                    }
                }
            }
            Event::SearchDone(result) => {
                self.searching = None;
                if let Err(msg) = result {
                    let transient = msg.contains("not ready");
                    // Within the calm wait the page keeps saying it is starting; the search is offered again after.
                    if !(transient && (self.is_starting() || self.waiting_for_adapter())) {
                        self.error_transient = transient;
                        self.error = Some(msg);
                    }
                }
            }
            Event::Progress { address, step } => {
                if let Some(Busy::Pairing { address: a, step: s }) = self.busy.as_mut() {
                    if *a == address {
                        *s = step;
                    }
                }
            }
            Event::Paired { address, result } => {
                self.busy = None;
                match result {
                    Ok(()) => {
                        self.notice = Some(format!("{} is connected. It reconnects by itself, even after sleep.", self.name_of(&address)));
                        self.update(&address, |d| (d.paired, d.trusted, d.connected) = (true, true, true));
                    }
                    Err(msg) => {
                        self.error_transient = false;
                        self.error = Some(msg);
                    }
                }
            }
            Event::Connected { address, connected, result } => {
                self.busy = None;
                match result {
                    Ok(()) => {
                        let name = self.name_of(&address);
                        self.notice = Some(if connected {
                            format!("{name} is connected.")
                        } else {
                            format!("{name} is disconnected.")
                        });
                        self.update(&address, |d| d.connected = connected);
                    }
                    Err(msg) => {
                        self.error_transient = false;
                        self.error = Some(msg);
                    }
                }
            }
            Event::LowLatencySet { address, on, result } => {
                let name = self.name_of(&address);
                match result {
                    Ok(Outcome::Switched(Some(codec))) => self.notice = Some(format!("{name} now uses {}.", codec_word(&codec))),
                    Ok(Outcome::Already(Some(codec))) if on => {
                        self.notice = Some(format!("{name} already uses its quickest codec ({}).", codec_word(&codec)))
                    }
                    Ok(Outcome::Already(Some(codec))) => self.notice = Some(format!("{name} already uses {}.", codec_word(&codec))),
                    Ok(Outcome::NotConnected | Outcome::Left) => self.notice = Some(format!("Saved. It takes effect the next time {name} connects.")),
                    Ok(_) => {}
                    Err(e) => {
                        eprintln!("bluetooth audio: {e}");
                        self.error_transient = false;
                        self.error = Some("The sound did not switch. Disconnect the device, then connect it again.".into());
                    }
                }
            }
            Event::Forgotten { address, result } => {
                self.busy = None;
                match result {
                    Ok(()) => {
                        self.notice = Some(format!("Forgot {}. Pair it again to use it.", self.name_of(&address)));
                        if let Some(s) = self.snap.as_mut() {
                            s.devices.retain(|d| d.address != address);
                        }
                        self.skip_polls = 1;
                        self.rebuild();
                    }
                    Err(msg) => {
                        self.error_transient = false;
                        self.error = Some(msg);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bluetooth::demo_devices;

    const CONFIRM: Button = Button::East;
    const CANCEL: Button = Button::South;

    /// The demo room, every device seen.
    fn room() -> Vec<Device> {
        demo_devices().into_iter().map(|d| d.device).collect()
    }

    fn snap(on: bool, devices: Vec<Device>) -> Snapshot {
        Snapshot {
            on: Some(on),
            devices,
            error: None,
        }
    }

    fn page_with(s: Snapshot) -> BluetoothPage {
        let mut p = BluetoothPage::new();
        p.event(Event::Poll(s));
        p
    }

    fn press(p: &mut BluetoothPage, b: Button) -> Action {
        p.press(b, CONFIRM, CANCEL)
    }

    fn go_to(p: &mut BluetoothPage, name: &str) {
        for _ in 0..p.rows().len() {
            if p.device(p.row()).is_some_and(|d| d.label() == name) {
                return;
            }
            press(p, Button::Down);
        }
        panic!("{name} is not in the list");
    }

    fn names(p: &BluetoothPage) -> Vec<&str> {
        p.shown.iter().map(|d| d.label()).collect()
    }

    #[test]
    fn controllers_come_first_paired_before_found_and_nameless_noise_is_left_out() {
        let p = page_with(snap(true, room()));
        assert_eq!(
            names(&p),
            [
                "Xbox Wireless Controller",
                "8BitDo Ultimate 2C Wireless",
                "DualSense Wireless Controller",
                "Pro Controller",
                "JBL Flip 5"
            ]
        );
        assert_eq!(p.hidden, 3, "three nameless devices nearby");
        assert_eq!(p.value(Row::Device(0)), "Paired");
        assert_eq!(p.value(Row::Device(1)), "Controller");
        assert_eq!(p.value(Row::Device(4)), "Audio");
        // A nameless controller is still shown, by its address.
        let mut nameless = room()[1].clone();
        nameless.name = None;
        let q = page_with(snap(true, vec![nameless]));
        assert_eq!(names(&q), ["00:00:5E:00:53:01"]);
    }

    /// 0.5.1: the switch took only A. Right switches it on, Left off, each only when it is the other way (a held key
    /// repeats); Search and the devices are actions and take neither.
    #[test]
    fn the_switch_takes_left_for_off_and_right_for_on() {
        let mut p = page_with(snap(false, room()));
        assert_eq!(press(&mut p, Button::Left), Action::Nothing, "already off");
        assert_eq!(press(&mut p, Button::Right), Action::SetEnabled(true));
        let mut p = page_with(snap(true, room()));
        assert_eq!(press(&mut p, Button::Right), Action::Nothing, "already on");
        assert_eq!(press(&mut p, Button::Left), Action::SetEnabled(false));
        let mut p = page_with(snap(true, room()));
        press(&mut p, Button::Down);
        assert_eq!((press(&mut p, Button::Left), press(&mut p, Button::Right)), (Action::Nothing, Action::Nothing), "not on Search");
    }

    #[test]
    fn off_shows_no_devices_and_the_switch_asks_for_on_then_off() {
        let mut p = page_with(snap(false, room()));
        assert!(p.shown.is_empty());
        assert_eq!(p.rows(), [Row::Switch, Row::Search]);
        assert_eq!(p.value(Row::Switch), "Off");
        assert_eq!(press(&mut p, CONFIRM), Action::SetEnabled(true));
        assert_eq!(p.value(Row::Switch), "Turning on");
        assert_eq!(press(&mut p, CONFIRM), Action::Nothing, "busy: a second press does nothing");
        p.event(Event::Switched { on: true, result: Ok(()) });
        assert_eq!(p.value(Row::Switch), "On");
        // The poll that was under way still says off: not believed.
        p.event(Event::Poll(snap(false, Vec::new())));
        assert!(p.on());
        p.event(Event::Poll(snap(true, room())));
        assert_eq!(p.shown.len(), 5);
        assert_eq!(press(&mut p, CONFIRM), Action::SetEnabled(false));
        p.event(Event::Switched { on: false, result: Ok(()) });
        assert!(p.shown.is_empty() && !p.on());
    }

    #[test]
    fn a_failed_switch_says_why() {
        let mut p = page_with(snap(false, Vec::new()));
        press(&mut p, CONFIRM);
        p.event(Event::Switched {
            on: true,
            result: Err("Bluetooth did not start.".into()),
        });
        assert_eq!(p.error.as_deref(), Some("Bluetooth did not start."));
        assert_eq!(p.busy, None);
        assert_eq!(p.value(Row::Switch), "Off");
        press(&mut p, CONFIRM);
        assert_eq!(p.error, None, "a new try clears the old message");
    }

    #[test]
    fn search_runs_for_a_while_and_a_second_press_stops_it() {
        let mut p = page_with(snap(true, Vec::new()));
        press(&mut p, Button::Down);
        assert_eq!(p.row(), Row::Search);
        assert_eq!(press(&mut p, CONFIRM), Action::Search { switch_on: false });
        assert!(p.searching.is_some());
        assert_eq!(p.label(Row::Search), "Stop searching");
        assert_eq!(p.value(Row::Search), "15 s");
        let flag = p.scan_stop.clone();
        assert_eq!(press(&mut p, CONFIRM), Action::StopSearch);
        assert!(flag.load(Ordering::Relaxed), "the running search is told to stop");
        assert!(p.searching.is_none());
        // A new search gets a new flag, and ends by itself.
        press(&mut p, CONFIRM);
        assert!(!p.scan_stop.load(Ordering::Relaxed));
        p.event(Event::SearchDone(Ok(())));
        assert!(p.searching.is_none());
        assert_eq!(p.label(Row::Search), "Search for devices");
    }

    #[test]
    fn searching_while_off_switches_on_first() {
        let mut p = page_with(snap(false, Vec::new()));
        press(&mut p, Button::Down);
        assert_eq!(press(&mut p, CONFIRM), Action::Search { switch_on: true });
        assert_eq!(p.busy, Some(Busy::Switching(true)));
        // The poll during the start still says off: the search goes on.
        p.event(Event::Poll(snap(false, Vec::new())));
        assert!(p.searching.is_some());
        p.event(Event::Switched { on: true, result: Ok(()) });
        assert!(p.on() && p.busy.is_none() && p.searching.is_some());
        // Switching on failed: no search either.
        let mut q = page_with(snap(false, Vec::new()));
        press(&mut q, Button::Down);
        press(&mut q, CONFIRM);
        q.event(Event::Switched {
            on: true,
            result: Err("no".into()),
        });
        assert!(q.searching.is_none() && q.error.is_some());
    }

    #[test]
    fn a_on_a_found_controller_stops_the_search_and_pairs_it_with_progress() {
        let mut p = page_with(snap(true, room()));
        press(&mut p, Button::Down);
        press(&mut p, CONFIRM);
        let scan = p.scan_stop.clone();
        go_to(&mut p, "8BitDo Ultimate 2C Wireless");
        assert_eq!(p.a_hint(), "Pair");
        assert_eq!(press(&mut p, CONFIRM), Action::Pair("00:00:5E:00:53:01".into()));
        assert!(scan.load(Ordering::Relaxed) && p.searching.is_none(), "discovery gets in the way of pairing");
        assert_eq!(p.value(p.row()), "Pairing");
        assert_eq!(press(&mut p, CONFIRM), Action::Nothing, "one thing at a time");
        for (step, word) in [(Step::Trusting, "Pairing"), (Step::Connecting, "Connecting")] {
            p.event(Event::Progress {
                address: "00:00:5E:00:53:01".into(),
                step,
            });
            assert_eq!(p.value(p.row()), word);
        }
        p.event(Event::Paired {
            address: "00:00:5E:00:53:01".into(),
            result: Ok(()),
        });
        assert_eq!(p.busy, None);
        assert_eq!(
            p.device(p.row()).unwrap().label(),
            "8BitDo Ultimate 2C Wireless",
            "the selection follows the device"
        );
        assert_eq!(p.value(p.row()), "Connected");
        assert!(p.notice.as_deref().unwrap().contains("reconnects by itself"));
        // The poll that was under way still says unpaired: not believed.
        p.event(Event::Poll(snap(true, room())));
        assert_eq!(p.value(p.row()), "Connected");
    }

    #[test]
    fn a_failed_pairing_shows_the_plain_reason() {
        let mut p = page_with(snap(true, room()));
        go_to(&mut p, "Pro Controller");
        press(&mut p, CONFIRM);
        p.event(Event::Paired {
            address: "98:B6:E9:12:34:56".into(),
            result: Err("The device declined the pairing. Put it in pairing mode first, then try again.".into()),
        });
        assert!(p.error.as_deref().unwrap().contains("pairing mode first"));
        assert_eq!(p.value(p.row()), "Controller", "still just found");
        assert_eq!(press(&mut p, CONFIRM), Action::Pair("98:B6:E9:12:34:56".into()), "and can be tried again");
        assert_eq!(p.error, None);
    }

    #[test]
    fn delayed_adapter_shows_starting_during_grace_and_recovers_automatically() {
        let t0 = Instant::now();
        let not_ready = Snapshot {
            on: Some(true),
            devices: Vec::new(),
            error: Some("No default controller available".into()),
        };

        // Scenario A: adapter comes up 15 s after opening the page (within STARTUP_GRACE).
        let mut p = BluetoothPage::new();
        p.event_at(Event::Poll(not_ready.clone()), t0);
        assert!(p.is_starting(), "initial not-ready must show Starting Bluetooth, not a red error");
        p.event_at(Event::Poll(not_ready.clone()), t0 + Duration::from_secs(15));
        assert!(p.is_starting(), "still starting at 15 s");
        p.event_at(Event::Poll(snap(true, room())), t0 + Duration::from_secs(18));
        assert!(!p.is_starting(), "ready once devices arrive");
        assert_eq!(p.shown.len(), 5);
        assert!(p.error.is_none());

        // Scenario B: slow UART chip (e.g. RTL8821CS taking ~3 minutes to attach hci0):
        // after STARTUP_GRACE (30 s), No default controller transitions to waiting_for_adapter() instead of a dead-end
        // error, and auto-recovers cleanly at t=191 s when hci0 finally comes up (even if an earlier search timed out).
        let mut q = BluetoothPage::new();
        q.event_at(Event::Poll(not_ready.clone()), t0);
        assert!(q.is_starting() && !q.waiting_for_adapter());
        q.event_at(Event::Poll(not_ready.clone()), t0 + STARTUP_GRACE);
        assert!(!q.is_starting() && q.waiting_for_adapter(), "after STARTUP_GRACE No default controller waits calmly for hci0");
        q.event_at(
            Event::SearchDone(Err("Bluetooth is not ready. Switch it off and on, then try again.".into())),
            t0 + STARTUP_GRACE + Duration::from_secs(1),
        );
        assert!(q.error.is_none() && q.waiting_for_adapter(), "a search that timed out inside the wait stays calm");
        q.event_at(Event::Poll(not_ready.clone()), t0 + Duration::from_secs(150));
        assert!(q.waiting_for_adapter(), "still waiting calmly at 150 s");
        q.event_at(Event::Poll(snap(true, room())), t0 + Duration::from_secs(171));
        assert!(!q.is_starting() && !q.waiting_for_adapter());
        assert!(q.error.is_none(), "healthy poll clears stale transient not-ready error");
        assert_eq!(q.shown.len(), 5, "page recovers automatically once hci0 appears at 171 s");

        // Scenario C: every not-ready answer (here bluetoothd timing out) waits as calmly as No default controller.
        let mut r = BluetoothPage::new();
        let timeout_snap = Snapshot {
            on: Some(true),
            devices: Vec::new(),
            error: Some("bluetoothctl devices: timed out".into()),
        };
        r.event_at(Event::Poll(timeout_snap.clone()), t0);
        assert!(r.is_starting());
        r.event_at(Event::Poll(timeout_snap), t0 + STARTUP_GRACE);
        assert!(r.waiting_for_adapter() && !r.gave_up(), "a timeout after STARTUP_GRACE is still a calm wait");
    }

    /// The stored pairings BlueZ lists while the adapter is still off, beside the not-ready state.
    fn stored_but_off(secs: u64) -> Snapshot {
        Snapshot {
            on: Some(true),
            devices: room().into_iter().filter(|d| d.paired).collect(),
            error: Some(format!("{}: Failed to set power on: org.bluez.Error.Failed ({secs} s)", crate::bluetooth::NOT_POWERED)),
        }
    }

    #[test]
    fn the_three_minute_wait_keeps_stored_devices_and_offers_a_retry_after() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let no_controller = Snapshot {
            on: Some(true),
            devices: Vec::new(),
            error: Some("No default controller available".into()),
        };
        let mut p = BluetoothPage::new();
        let phase = |p: &BluetoothPage| (p.is_starting(), p.waiting_for_adapter(), p.gave_up());
        p.event_at(Event::Poll(no_controller.clone()), at(0));
        assert_eq!(phase(&p), (true, false, false), "0 s: starting");
        // hci0 registers, BlueZ lists its stored pairings, switching the adapter on fails: still starting, list shown.
        p.event_at(Event::Poll(stored_but_off(29)), at(29));
        assert_eq!(phase(&p), (true, false, false), "29 s: starting, stored pairings do not end the recovery");
        assert!(!p.shown.is_empty() && p.shown.iter().all(|d| d.paired), "the stored list shows meanwhile");
        p.event_at(Event::Poll(stored_but_off(31)), at(31));
        assert_eq!(phase(&p), (false, true, false), "31 s: waiting, a second failed power-on is no error yet");
        assert!(p.error.is_none());
        p.event_at(Event::Poll(no_controller.clone()), at(120));
        assert_eq!(phase(&p), (false, true, false), "120 s: still waiting");
        p.event_at(Event::Poll(stored_but_off(179)), at(179));
        assert_eq!(phase(&p), (false, true, false), "179 s: still waiting");
        p.event_at(Event::Poll(stored_but_off(181)), at(181));
        assert_eq!(phase(&p), (false, false, true), "181 s: gave up and says so");
        assert!(!p.shown.is_empty(), "the stored list stays");
        // Search is the way to try again: the calm wait starts over, and the search runs (it switches on first).
        p.select(Row::Search);
        assert_eq!(press(&mut p, CONFIRM), Action::Search { switch_on: false });
        assert!(p.is_starting(), "a retry starts the calm wait over");
        // The adapter is finally ready.
        p.event_at(Event::Poll(snap(true, room())), at(200));
        assert_eq!(phase(&p), (false, false, false));
        assert!(p.error.is_none() && p.snap.as_ref().is_some_and(Snapshot::confirmed));
    }

    #[test]
    fn switching_off_or_leaving_ends_the_wait_and_its_poller() {
        let t0 = Instant::now();
        let mut p = BluetoothPage::new();
        p.event_at(Event::Poll(stored_but_off(0)), t0);
        assert!(p.is_starting());
        p.event_at(Event::Poll(snap(false, Vec::new())), t0 + Duration::from_secs(5));
        assert!(!p.is_starting() && !p.waiting_for_adapter() && !p.gave_up());
        // Back on much later: a new wait from there, not the old one run out.
        p.event_at(Event::Poll(stored_but_off(400)), t0 + Duration::from_secs(400));
        assert!(p.is_starting(), "a new wait after switching off and on");
        let (alive, scan) = (p.alive.clone(), p.scan_stop.clone());
        drop(p);
        assert!(!alive.load(Ordering::Relaxed), "the poller of a page left by HOME ends too");
        assert!(scan.load(Ordering::Relaxed));
    }

    #[test]
    fn a_on_a_paired_device_connects_or_disconnects() {
        let mut p = page_with(snap(true, room()));
        go_to(&mut p, "Xbox Wireless Controller");
        assert_eq!(p.a_hint(), "Connect");
        assert_eq!(press(&mut p, CONFIRM), Action::Connect("4C:B9:9B:0A:1B:2C".into()));
        assert_eq!(p.value(p.row()), "Connecting");
        p.event(Event::Connected {
            address: "4C:B9:9B:0A:1B:2C".into(),
            connected: true,
            result: Ok(()),
        });
        assert_eq!(p.value(p.row()), "Connected");
        assert_eq!(p.a_hint(), "Disconnect");
        assert_eq!(press(&mut p, CONFIRM), Action::Disconnect("4C:B9:9B:0A:1B:2C".into()));
        p.event(Event::Connected {
            address: "4C:B9:9B:0A:1B:2C".into(),
            connected: false,
            result: Err("It did not disconnect. Switch the device off instead.".into()),
        });
        assert_eq!(p.value(p.row()), "Connected", "unchanged when it failed");
        assert!(p.error.is_some());
    }

    #[test]
    fn x_asks_and_x_again_forgets_a_paired_device() {
        let mut p = page_with(snap(true, room()));
        go_to(&mut p, "Xbox Wireless Controller");
        assert!(p.can_forget());
        assert_eq!(press(&mut p, Button::North), Action::Nothing, "the first X only asks");
        assert!(p.describe(p.row()).contains("X again"));
        assert_eq!(press(&mut p, CANCEL), Action::Nothing, "B takes the question back, it does not close the page");
        assert!(p.confirm_forget.is_none() && p.alive.load(Ordering::Relaxed));
        press(&mut p, Button::North);
        press(&mut p, Button::Down);
        assert!(p.confirm_forget.is_none(), "moving away takes it back too");
        press(&mut p, Button::Up);
        press(&mut p, Button::North);
        assert_eq!(press(&mut p, Button::North), Action::Forget("4C:B9:9B:0A:1B:2C".into()));
        assert_eq!(p.value(p.row()), "Forgetting");
        p.event(Event::Forgotten {
            address: "4C:B9:9B:0A:1B:2C".into(),
            result: Ok(()),
        });
        assert!(!names(&p).contains(&"Xbox Wireless Controller"));
        assert!(p.notice.as_deref().unwrap().starts_with("Forgot Xbox"));
        // Found devices cannot be forgotten.
        go_to(&mut p, "JBL Flip 5");
        assert!(!p.can_forget());
        assert_eq!(press(&mut p, Button::North), Action::Nothing);
        assert!(p.confirm_forget.is_none());
    }

    #[test]
    fn b_closes_the_page_and_stops_the_poller_and_the_search() {
        let mut p = page_with(snap(true, Vec::new()));
        press(&mut p, Button::Down);
        press(&mut p, CONFIRM);
        let scan = p.scan_stop.clone();
        assert_eq!(press(&mut p, CANCEL), Action::Close);
        assert!(!p.alive.load(Ordering::Relaxed));
        assert!(scan.load(Ordering::Relaxed));
    }

    #[test]
    fn switched_off_elsewhere_ends_the_search_and_empties_the_list() {
        let mut p = page_with(snap(true, room()));
        press(&mut p, Button::Down);
        press(&mut p, CONFIRM);
        go_to(&mut p, "JBL Flip 5");
        p.event(Event::Poll(snap(false, Vec::new())));
        assert!(p.searching.is_none());
        assert!(p.shown.is_empty());
        assert_eq!(p.sel, 1, "the selection stays inside the shorter list");
    }

    #[test]
    fn the_selection_stays_on_its_device_when_the_list_changes() {
        let mut p = page_with(snap(true, room()));
        go_to(&mut p, "JBL Flip 5");
        let mut more = room();
        more.push(Device {
            address: "11:22:33:44:55:66".into(),
            name: Some("Another Gamepad".into()),
            icon: Some("input-gaming".into()),
            ..Device::default()
        });
        p.event(Event::Poll(snap(true, more)));
        assert_eq!(p.device(p.row()).unwrap().label(), "JBL Flip 5");
    }

    /// The room with the JBL speaker paired and connected, and the page able to switch codecs.
    fn audio_page(choices: Choices) -> BluetoothPage {
        let mut devices = room();
        let jbl = devices.iter_mut().find(|d| d.label() == "JBL Flip 5").unwrap();
        (jbl.paired, jbl.connected) = (true, true);
        let mut p = BluetoothPage::new();
        p.latency = Some(choices);
        p.event(Event::Poll(snap(true, devices)));
        p
    }

    const JBL: &str = "A0:5A:5D:11:22:33";

    #[test]
    fn a_paired_speaker_has_low_latency_on_out_of_the_box_and_controllers_never() {
        let p = audio_page(Choices::default());
        let rows = p.rows();
        let jbl = p.shown.iter().position(|d| d.address == JBL).unwrap();
        let at = rows.iter().position(|r| *r == Row::Device(jbl)).unwrap();
        assert_eq!(rows[at + 1], Row::LowLatency(jbl), "right below its device");
        assert_eq!(p.label(Row::LowLatency(jbl)), "Low latency");
        assert_eq!(p.value(Row::LowLatency(jbl)), "On", "on until the player switches it off");
        assert_eq!(rows.iter().filter(|r| matches!(r, Row::LowLatency(_))).count(), 1, "the paired Xbox controller has none");
        // Found (not paired) headphones have none yet; nor does a system without PipeWire (Brick, dArkOS).
        assert!(page_with(snap(true, room())).rows().iter().all(|r| !matches!(r, Row::LowLatency(_))));
        let mut no_pw = audio_page(Choices::default());
        no_pw.latency = None;
        no_pw.event(Event::Poll(snap(true, room())));
        assert!(no_pw.rows().iter().all(|r| !matches!(r, Row::LowLatency(_))));
        // A controller that says it is audio too (a pad with a headset jack) stays a controller.
        let mut pad = room()[0].clone();
        pad.class = Some(0x240404);
        assert_eq!(pad.kind(), Kind::Gamepad);
        let q = {
            let mut q = BluetoothPage::new();
            q.latency = Some(Choices::default());
            q.event(Event::Poll(snap(true, vec![pad])));
            q
        };
        assert_eq!(q.rows(), [Row::Switch, Row::Search, Row::Device(0)]);
    }

    #[test]
    fn low_latency_switches_with_a_and_left_right_and_says_what_plays() {
        let mut p = audio_page(Choices::default());
        let jbl = p.shown.iter().position(|d| d.address == JBL).unwrap();
        p.select(Row::LowLatency(jbl));
        assert_eq!(p.a_hint(), "Switch");
        assert!(!p.can_forget(), "X does not forget from the switch row");
        assert_eq!(press(&mut p, Button::Right), Action::Nothing, "already on");
        assert_eq!(press(&mut p, Button::Left), Action::SetLowLatency { address: JBL.into(), on: false });
        assert_eq!(p.value(p.row()), "Off");
        assert!(!p.latency.as_ref().unwrap().low_latency(JBL), "kept in the choices the App saves");
        p.event(Event::LowLatencySet {
            address: JBL.into(),
            on: false,
            result: Ok(Outcome::Switched(Some("aac".into()))),
        });
        assert_eq!(p.notice.as_deref(), Some("JBL Flip 5 now uses AAC."));
        assert_eq!(press(&mut p, CONFIRM), Action::SetLowLatency { address: JBL.into(), on: true });
        assert_eq!(p.value(p.row()), "On");
        p.event(Event::LowLatencySet {
            address: JBL.into(),
            on: true,
            result: Ok(Outcome::Switched(Some("sbc".into()))),
        });
        assert_eq!(p.notice.as_deref(), Some("JBL Flip 5 now uses SBC."));
        p.event(Event::LowLatencySet {
            address: JBL.into(),
            on: true,
            result: Ok(Outcome::Already(Some("aptx".into()))),
        });
        assert_eq!(p.notice.as_deref(), Some("JBL Flip 5 already uses its quickest codec (aptX)."));
        p.event(Event::LowLatencySet {
            address: JBL.into(),
            on: true,
            result: Ok(Outcome::NotConnected),
        });
        assert!(p.notice.as_deref().unwrap().contains("next time JBL Flip 5 connects"));
        p.event(Event::LowLatencySet {
            address: JBL.into(),
            on: true,
            result: Err("pactl: Failure".into()),
        });
        assert!(p.error.as_deref().unwrap().contains("did not switch"));
        // The selection stays on the switch when a poll comes in.
        p.event(Event::Poll(snap(true, p.snap.clone().unwrap().devices)));
        assert_eq!(p.row(), Row::LowLatency(jbl));
    }

    #[test]
    fn a_device_switched_off_before_shows_off() {
        let mut c = Choices::default();
        c.set(JBL, false);
        let p = audio_page(c);
        let jbl = p.shown.iter().position(|d| d.address == JBL).unwrap();
        assert_eq!(p.value(Row::LowLatency(jbl)), "Off");
    }

    #[test]
    fn up_and_down_wrap_and_every_row_has_words() {
        let mut p = page_with(snap(true, room()));
        press(&mut p, Button::Up);
        assert_eq!(p.row(), Row::Device(4));
        press(&mut p, Button::Down);
        assert_eq!(p.row(), Row::Switch);
        for r in p.rows() {
            assert!(!p.label(r).is_empty());
            assert!(!p.describe(r).is_empty());
        }
        let q = audio_page(Choices::default());
        for r in q.rows() {
            assert!(!q.label(r).is_empty() && !q.describe(r).is_empty(), "{r:?}");
        }
        assert_eq!(BluetoothPage::new().value(Row::Switch), "", "nothing known yet");
        assert_eq!(page_with(Snapshot::default()).value(Row::Switch), "Not available");
    }

    /// The pause menu's page: a room with a paired controller, paired headphones and devices only found nearby.
    fn in_game_with(s: Snapshot) -> BluetoothPage {
        let mut p = BluetoothPage::in_game();
        p.event(Event::Poll(s));
        p
    }

    fn in_game_room() -> Vec<Device> {
        let mut devices = room();
        for d in devices.iter_mut().filter(|d| d.label() == "JBL Flip 5") {
            (d.paired, d.trusted) = (true, true);
        }
        devices
    }

    /// Options › Bluetooth lists the switch and the paired devices only (controllers first): nothing found nearby, no
    /// Search, no Low latency rows; X forgets nothing there; every row says what A does and where new devices pair.
    #[test]
    fn the_pause_menu_page_lists_paired_devices_only_and_forgets_nothing() {
        let mut p = in_game_with(snap(true, in_game_room()));
        p.latency = Some(Choices::default());
        let labels: Vec<String> = p.rows().into_iter().map(|r| p.label(r)).collect();
        assert_eq!(labels, ["Bluetooth", "Xbox Wireless Controller", "JBL Flip 5"]);
        assert_eq!(p.in_game_note(), None);
        go_to(&mut p, "Xbox Wireless Controller");
        assert_eq!(press(&mut p, Button::North), Action::Nothing);
        assert_eq!(p.confirm_forget, None, "X never asks to forget in the game");
        assert_eq!(p.in_game_action(), Some("Connect"));
        assert!(p.describe(Row::Switch).contains("Settings \u{203a} Connections \u{203a} Bluetooth"), "{}", p.describe(Row::Switch));
        assert_eq!(p.describe(p.row()), "A connects it. Turn it on first.");
        // The full Settings page keeps its search and the found devices.
        let full = page_with(snap(true, in_game_room()));
        assert!(full.rows().contains(&Row::Search) && full.shown.len() > 2);
    }

    /// A on paired headphones connects them: the row says Connecting while the work runs (A waits, the cursor still
    /// moves), then Connected with a line saying so; A again disconnects; a failure says why and the row is as before.
    #[test]
    fn a_connects_and_disconnects_a_paired_device_in_the_pause_menu() {
        let mut p = in_game_with(snap(true, in_game_room()));
        go_to(&mut p, "JBL Flip 5");
        let row = p.row();
        let speaker = "A0:5A:5D:11:22:33".to_string();
        assert_eq!(press(&mut p, CONFIRM), Action::Connect(speaker.clone()));
        assert_eq!(p.value(row), "Connecting");
        assert_eq!(p.in_game_action(), None, "no A hint while it works");
        assert_eq!(p.describe(row), "", "no line promising what A does while it works");
        assert_eq!(press(&mut p, CONFIRM), Action::Nothing, "A waits for the work under way");
        press(&mut p, Button::Up);
        assert_ne!(p.row(), row, "the menu still answers meanwhile");
        press(&mut p, Button::Down);
        p.event(Event::Connected { address: speaker.clone(), connected: true, result: Ok(()) });
        assert_eq!(p.value(row), "Connected");
        assert_eq!(p.notice.as_deref(), Some("JBL Flip 5 is connected."));
        assert_eq!(p.in_game_action(), Some("Disconnect"));
        assert!(p.describe(row).starts_with("A disconnects it. The sound goes back to the speaker."), "{}", p.describe(row));
        assert_eq!(press(&mut p, CONFIRM), Action::Disconnect(speaker.clone()));
        assert_eq!(p.value(row), "Disconnecting");
        p.event(Event::Connected { address: speaker.clone(), connected: false, result: Err("It did not answer. Switch the device off instead.".into()) });
        assert_eq!(p.value(row), "Connected", "a failed disconnect leaves it connected");
        assert_eq!(p.error.as_deref(), Some("It did not answer. Switch the device off instead."));
        assert_eq!(p.in_game_action(), Some("Disconnect"));
    }

    /// A connect started on a page that was left with B and opened again (or before the work now under way) comes back
    /// late: its result neither ends the newer work's Connecting nor says anything; the newer work's own result does.
    #[test]
    fn a_late_result_of_earlier_work_never_ends_the_work_under_way() {
        let speaker = "A0:5A:5D:11:22:33".to_string();
        let mut first = in_game_with(snap(true, in_game_room()));
        go_to(&mut first, "JBL Flip 5");
        let action = press(&mut first, CONFIRM);
        assert_eq!(action, Action::Connect(speaker.clone()));
        let old = first.op_for(&action);
        assert_eq!(press(&mut first, CANCEL), Action::Close);
        drop(first);

        let mut p = in_game_with(snap(true, in_game_room()));
        go_to(&mut p, "JBL Flip 5");
        let row = p.row();
        let action = press(&mut p, CONFIRM);
        let new = p.op_for(&action);
        assert_ne!(old, new);
        let late = |op| Event::From { op, event: Box::new(Event::Connected { address: speaker.clone(), connected: true, result: Ok(()) }) };
        p.event(late(old));
        assert_eq!(p.busy, Some(Busy::Connecting(speaker.clone())), "the earlier page's result left the work under way alone");
        assert_eq!((p.value(row).as_str(), p.notice.as_deref()), ("Connecting", None));
        p.event(late(0));
        assert_eq!(p.busy, Some(Busy::Connecting(speaker.clone())), "unnumbered work is nobody's");
        p.event(late(new));
        assert_eq!((p.busy.as_ref(), p.value(row).as_str()), (None, "Connected"));
        assert_eq!(p.notice.as_deref(), Some("JBL Flip 5 is connected."));
        // A disconnect after it: the connect's result, delivered twice, does not end it either.
        let action = press(&mut p, CONFIRM);
        assert_eq!(action, Action::Disconnect(speaker.clone()));
        p.event(late(new));
        assert_eq!(p.busy, Some(Busy::Disconnecting(speaker.clone())));
    }

    /// Nothing to connect: off says so and A turns it on; on with nothing paired shows a line in place of the list and
    /// points to Settings; a handheld without Bluetooth says so and A does nothing; before the first look a line says
    /// it is looking (the page is never an empty gap).
    #[test]
    fn the_pause_menu_page_says_why_nothing_is_listed() {
        let mut off = in_game_with(snap(false, Vec::new()));
        assert_eq!((off.rows().len(), off.value(Row::Switch).as_str(), off.in_game_note()), (1, "Off", None));
        assert!(off.describe(Row::Switch).starts_with("Bluetooth is off. A turns it on."), "{}", off.describe(Row::Switch));
        assert_eq!(off.in_game_action(), Some("Turn on"));
        assert_eq!(press(&mut off, CONFIRM), Action::SetEnabled(true));
        let empty = in_game_with(snap(true, room().into_iter().map(|mut d| { d.paired = false; d }).collect()));
        assert_eq!(empty.rows(), [Row::Switch], "found devices never show in the game");
        assert_eq!(empty.in_game_note(), Some("No paired devices yet"));
        assert!(empty.describe(Row::Switch).contains("Settings \u{203a} Connections \u{203a} Bluetooth"));
        assert_eq!(empty.in_game_action(), Some("Turn off"));
        let mut none = in_game_with(Snapshot::default());
        assert_eq!(none.in_game_note(), Some("Bluetooth is not available"));
        assert_eq!((none.in_game_action(), press(&mut none, CONFIRM)), (None, Action::Nothing));
        let starting = in_game_with(Snapshot { on: Some(true), devices: Vec::new(), error: Some("No default controller available".into()) });
        assert_eq!(starting.in_game_note(), Some("Bluetooth is starting"));
        let first = BluetoothPage::in_game();
        assert_eq!((first.in_game_note(), first.in_game_action()), (None, None), "the painter says it is looking");
        assert_eq!(first.describe(Row::Switch), "", "still looking: never \"Bluetooth is off\"");
    }

    /// B leaves the pause menu's page and ends its poller; a connect under way is not waited for.
    #[test]
    fn b_leaves_the_pause_menu_page_without_waiting() {
        let mut p = in_game_with(snap(true, in_game_room()));
        go_to(&mut p, "JBL Flip 5");
        press(&mut p, CONFIRM);
        let alive = p.alive.clone();
        assert_eq!(press(&mut p, CANCEL), Action::Close);
        assert!(!alive.load(Ordering::Relaxed));
    }
}
