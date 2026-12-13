//! Part of the pocket-ui binary: the App's side of `pocket_ui::bluetooth` and `pocket_ui::bluetooth_page`.
//! Settings > Bluetooth: the switch the quick settings have too, a search, and pairing controllers in one press.
//! Every call into the system runs on a thread (`bluetooth::spawn`): the UI thread only hands work over and paints.
//! A controller that connects is picked up by the pad supervisor (`pad::linux::supervise`) within a second.
//! Headphones and speakers get Low latency (`bt_latency`): kept per device, applied by a watcher thread when they connect.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pocket_ui::bluetooth::{self, Bluetooth, Bluetoothctl, MockBluetooth, Pace, Step, SEARCH_SECS};
use pocket_ui::bluetooth_page::{Action, BluetoothPage, Busy, Event, Row, Snapshot};
use pocket_ui::bt_latency::{self, Choices, MockProfiles, Pactl, Profiles};
use pocket_ui::gfx::Canvas;
use pocket_ui::kept::Kept;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::system_ctl::SharedHw;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// How often the open page looks at the devices.
const POLL_EVERY: Duration = Duration::from_secs(2);
/// How long a search waits for the adapter after Bluetooth was switched on (slow UART chips can take 15-25 s).
const READY_WITHIN: Duration = Duration::from_secs(30);
/// Where ROCKNIX keeps `controllers.bluetooth.enabled`, which `rocknix-bluetooth enable|disable` sets.
const SYSTEM_CFG: &str = "/storage/.config/system/configs/system.cfg";
/// The Settings list has the switch read from system.cfg (on a thread, `kept`) at most this often.
const LIST_VALUE_FOR: Duration = Duration::from_secs(2);
/// Below the list: status and what to do.
const DETAILS_H: i32 = 270;

/// What the App keeps of Bluetooth: the backend, the open page, and the switch as the Settings list shows it.
pub(crate) struct BluetoothUi {
    hw: SharedHw,
    bt: Arc<dyn Bluetooth>,
    /// `bt` is `bluetoothctl`; otherwise the mock (desktop, virtual device, `--snapshot`).
    real: bool,
    page: Option<BluetoothPage>,
    /// On or off for the Settings list: read on a thread (`kept`), set by the page when it saw the switch.
    seen: Arc<Kept<bool>>,
    /// Switches the codec of headphones: `pactl` where PipeWire runs, the mock beside the mock devices; `None` on the
    /// Brick (BlueALSA, no codec choice).
    profiles: Option<Arc<dyn Profiles>>,
    /// The Low latency choices, shared with the watcher.
    choices: Arc<Mutex<Choices>>,
    data_dir: PathBuf,
}

impl BluetoothUi {
    /// `service`: the system has ROCKNIX's Bluetooth service (`system_ctl::Caps::bluetooth`).
    pub fn load(hw: SharedHw, service: bool, data_dir: PathBuf) -> BluetoothUi {
        let ctl = if service { Bluetoothctl::system() } else { None };
        let real = ctl.is_some();
        let profiles: Option<Arc<dyn Profiles>> = match (real, brick_bluetooth()) {
            (true, true) => None,
            (true, false) => Pactl::system().map(|p| Arc::new(p) as Arc<dyn Profiles>),
            (false, _) => Some(Arc::new(MockProfiles::new(bt_latency::demo_cards()))),
        };
        let choices = Arc::new(Mutex::new(Choices::load(&data_dir)));
        // Headphones that connect by themselves (after sleep, switched on) get their choice without the page open.
        if let (true, Some(p)) = (real, &profiles) {
            bt_latency::watch(p.clone(), choices.clone(), bt_latency::system_links, Arc::new(AtomicBool::new(false)));
        }
        let bt: Arc<dyn Bluetooth> = match ctl {
            Some(c) => Arc::new(c),
            // The virtual device and the desktop: an imagined room, at a believable pace.
            None => Arc::new(MockBluetooth::demo(Duration::from_millis(1200), Duration::from_secs(SEARCH_SECS))),
        };
        println!("bluetooth: {}", if real { "bluetoothctl" } else { "mock devices" });
        BluetoothUi {
            hw,
            bt,
            real,
            page: None,
            seen: Kept::new("bluetooth-row"),
            profiles,
            choices,
            data_dir,
        }
    }
}

/// The standalone Brick reads its running service, not ROCKNIX's setting.
fn brick_bluetooth() -> bool {
    #[cfg(feature = "brick")]
    { pocket_ui::device::brick() && pocket_ui::brick_profile::standalone() }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// `controllers.bluetooth.enabled=1` in ROCKNIX's system.cfg.
fn enabled_file(file: &std::path::Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|cfg| enabled_in(&cfg))
}

fn enabled_in(cfg: &str) -> bool {
    cfg.lines().any(|l| l.trim() == "controllers.bluetooth.enabled=1")
}

/// What the page sees: the switch as the quick settings read it, and BlueZ's devices while it is on. With
/// `confirm_power` it also makes sure the adapter is switched on (`bluetooth::poll_devices_recovering`).
fn look(hw: &SharedHw, bt: &dyn Bluetooth, confirm_power: bool) -> Snapshot {
    let on = hw.bluetooth();
    if on != Some(true) {
        return Snapshot { on, ..Snapshot::default() };
    }
    let polled = bluetooth::poll_devices_recovering(bt, confirm_power);
    Snapshot {
        on,
        devices: polled.devices,
        error: polled.error,
    }
}

/// Switches with `rocknix-bluetooth`, like the quick settings, and says whether it took.
fn switch(hw: &SharedHw, bt: &dyn Bluetooth, on: bool) -> Result<(), String> {
    hw.set_bluetooth(on);
    match hw.bluetooth() {
        Some(now) if now == on => {
            if on {
                // Best-effort nudge to unblock rfkill or power on hci0 right away; slow bring-up finishes via polling.
                let _ = bt.ready();
            }
            Ok(())
        }
        _ if on => Err("Bluetooth did not start. Try again in a moment.".into()),
        _ => Err("Bluetooth did not stop. Try again in a moment.".into()),
    }
}

/// Waits until the adapter is up (after switching on it takes a moment), then searches.
fn search(bt: &dyn Bluetooth, stop: &AtomicBool) -> Result<(), String> {
    let until = Instant::now() + READY_WITHIN;
    loop {
        match bt.ready() {
            Ok(()) => break,
            Err(_) if stop.load(Ordering::Relaxed) => return Ok(()),
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(500)),
            Err(e) => {
                eprintln!("bluetooth: not ready for a search: {e}");
                return Err("Bluetooth is not ready. Switch it off and on, then try again.".into());
            }
        }
    }
    bt.scan(SEARCH_SECS, stop).map_err(|e| {
        eprintln!("bluetooth: search: {e}");
        "The search did not start. Switch Bluetooth off and on, then try again.".to_string()
    })
}

impl App {
    /// Text for the Settings list: "On >" / "Off >", from memory; ">" alone until the first read is in. The switch is
    /// read from system.cfg (the mock: from memory) on a thread, never here.
    pub(crate) fn bluetooth_list_value(&mut self) -> String {
        let (real, hw, proxy) = (self.bluetooth.real, self.bluetooth.hw.clone(), self.proxy.clone());
        self.bluetooth.seen.refresh(
            LIST_VALUE_FOR,
            move || if real && !brick_bluetooth() { enabled_file(std::path::Path::new(SYSTEM_CFG)) } else { hw.bluetooth() == Some(true) },
            move || {
                let _ = proxy.send_event(UserEvent::SettingsValues);
            },
        );
        match self.bluetooth.seen.get() {
            Some(on) => format!("{} >", if on { "On" } else { "Off" }),
            None => ">".into(),
        }
    }

    /// `--snapshot settings…`: the row's value read at once (never so in the running app).
    pub(crate) fn bluetooth_row_now(&self) {
        let ui = &self.bluetooth;
        ui.seen.set(if ui.real && !brick_bluetooth() { enabled_file(std::path::Path::new(SYSTEM_CFG)) } else { ui.hw.bluetooth() == Some(true) });
    }

    pub(crate) fn open_bluetooth(&mut self) -> Option<SettingsPage> {
        let mut page = BluetoothPage::new();
        page.latency = self.latency_choices();
        let (alive, proxy, hw, bt) = (page.alive.clone(), self.proxy.clone(), self.bluetooth.hw.clone(), self.bluetooth.bt.clone());
        // Every call is bounded by a timeout, and the UI never waits for one.
        std::thread::spawn(move || {
            // Stored pairings show before the adapter is on: until a look confirms it is usable, each look switches
            // it on again (the first one too, the adapter may be off from boot).
            let mut confirm_power = true;
            while alive.load(Ordering::Relaxed) {
                let snap = look(&hw, &*bt, confirm_power);
                confirm_power = !snap.confirmed();
                if !alive.load(Ordering::Relaxed) {
                    break;
                }
                let _ = proxy.send_event(UserEvent::Bluetooth(Event::Poll(snap)));
                let until = Instant::now() + POLL_EVERY;
                while alive.load(Ordering::Relaxed) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        self.bluetooth.page = Some(page);
        Some(SettingsPage::Bluetooth)
    }

    /// The Low latency choices for a new page, `None` where codecs can't be switched.
    fn latency_choices(&self) -> Option<Choices> {
        let ui = &self.bluetooth;
        ui.profiles.as_ref().map(|_| ui.choices.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn send_bluetooth(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, e: Event) {
        let _ = proxy.send_event(UserEvent::Bluetooth(e));
    }

    pub(crate) fn bluetooth_input(&mut self, b: Button) -> Option<SettingsPage> {
        let (proxy, hw, bt) = (self.proxy.clone(), self.bluetooth.hw.clone(), self.bluetooth.bt.clone());
        let (profiles, choices, data_dir) = (self.bluetooth.profiles.clone(), self.bluetooth.choices.clone(), self.bluetooth.data_dir.clone());
        let Some(page) = self.bluetooth.page.as_mut() else {
            return Some(SettingsPage::List(super::settings_row("Bluetooth")));
        };
        let was_searching = page.searching.is_some();
        let action = page.press(b, CONFIRM, CANCEL);
        let connect = matches!(action, Action::Connect(_));
        match action {
            Action::Nothing | Action::StopSearch => {}
            Action::Close => {
                self.bluetooth.page = None;
                // Read again for the list (the page may have switched it); shown as last seen until then.
                self.bluetooth.seen.stale();
                return Some(SettingsPage::List(super::settings_row("Bluetooth")));
            }
            Action::SetEnabled(on) => {
                bluetooth::spawn(
                    "bt-switch",
                    move || switch(&hw, &*bt, on),
                    move |result| Self::send_bluetooth(&proxy, Event::Switched { on, result }),
                );
            }
            Action::Search { switch_on } => {
                let stop = page.scan_stop.clone();
                let tx = proxy.clone();
                bluetooth::spawn(
                    "bt-search",
                    move || {
                        if switch_on {
                            let result = switch(&hw, &*bt, true);
                            Self::send_bluetooth(
                                &tx,
                                Event::Switched {
                                    on: true,
                                    result: result.clone(),
                                },
                            );
                            result?;
                        }
                        search(&*bt, &stop)
                    },
                    move |result| Self::send_bluetooth(&proxy, Event::SearchDone(result)),
                );
            }
            Action::Pair(address) => {
                let tx = proxy.clone();
                bluetooth::spawn(
                    "bt-pair",
                    move || {
                        // The search was told to stop; give its bluetoothctl a moment to end the discovery.
                        if was_searching {
                            std::thread::sleep(Duration::from_millis(500));
                        }
                        let progress = address.clone();
                        let result = bluetooth::pair_trust_connect(&*bt, &address, Pace::default(), &mut |step| {
                            Self::send_bluetooth(
                                &tx,
                                Event::Progress {
                                    address: progress.clone(),
                                    step,
                                },
                            );
                        });
                        (address, result)
                    },
                    move |(address, result)| Self::send_bluetooth(&proxy, Event::Paired { address, result }),
                );
            }
            Action::Connect(address) | Action::Disconnect(address) => {
                bluetooth::spawn(
                    "bt-connect",
                    move || {
                        let result = if connect {
                            if was_searching {
                                std::thread::sleep(Duration::from_millis(500));
                            }
                            match bt.connect(&address) {
                                Err(e) if !e.contains("AlreadyConnected") && !bt.info(&address).is_some_and(|d| d.connected) => {
                                    Err(bluetooth::explain(Step::Connecting, &e))
                                }
                                _ => Ok(()),
                            }
                        } else {
                            bt.disconnect(&address).map_err(|e| bluetooth::explain(Step::Disconnecting, &e))
                        };
                        (address, result)
                    },
                    move |(address, result)| {
                        Self::send_bluetooth(
                            &proxy,
                            Event::Connected {
                                address,
                                connected: connect,
                                result,
                            },
                        )
                    },
                );
            }
            Action::SetLowLatency { address, on } => {
                let Some(profiles) = profiles else { return Some(SettingsPage::Bluetooth) };
                bluetooth::spawn(
                    "bt-latency",
                    move || {
                        {
                            let mut kept = choices.lock().unwrap_or_else(|e| e.into_inner());
                            kept.set(&address, on);
                            if let Err(e) = kept.save(&data_dir) {
                                eprintln!("bluetooth audio: can't keep the choice: {e}");
                            }
                        }
                        let result = bt_latency::apply_to(&*profiles, &address, on);
                        (address, result)
                    },
                    move |(address, result)| Self::send_bluetooth(&proxy, Event::LowLatencySet { address, on, result }),
                );
            }
            Action::Forget(address) => {
                bluetooth::spawn(
                    "bt-forget",
                    move || {
                        let result = bt.remove(&address).map_err(|e| bluetooth::explain(Step::Forgetting, &e));
                        (address, result)
                    },
                    move |(address, result)| Self::send_bluetooth(&proxy, Event::Forgotten { address, result }),
                );
            }
        }
        Some(SettingsPage::Bluetooth)
    }

    pub(crate) fn bluetooth_event(&mut self, e: Event) {
        // Headphones connected from the page get their Low latency choice at once (the watcher would a little later).
        if let Event::Paired { address, result: Ok(()) } | Event::Connected { address, connected: true, result: Ok(()) } = &e {
            let ui = self.bluetooth.get_mut();
            let audio = ui.page.as_ref().and_then(|p| p.shown.iter().find(|d| d.address == *address)).is_some_and(|d| d.kind() == bluetooth::Kind::Audio);
            if let (true, Some(profiles)) = (audio, ui.profiles.clone()) {
                let (address, on) = (address.clone(), ui.choices.lock().unwrap_or_else(|e| e.into_inner()).low_latency(address));
                bluetooth::spawn("bt-latency", move || bt_latency::apply_to(&*profiles, &address, on), |result| match result {
                    Ok(bt_latency::Outcome::Switched(codec)) => {
                        println!("bluetooth audio: connected headphones now play {}", codec.as_deref().map_or_else(|| "?".into(), bt_latency::codec_word))
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("bluetooth audio: {e}"),
                });
            }
        }
        // A forgotten controller gives up its player number (`players::Order::forget`); its button layout stays, for
        // when it is paired again. Off the UI thread, in the same serialized transaction as the other order writes.
        if let Event::Forgotten { address, result: Ok(()) } = &e {
            let (dir, key) = (self.data_dir.clone(), format!("bt:{}", address.to_lowercase()));
            std::thread::spawn(move || {
                if let Err(err) = pocket_ui::players::Order::forget(&dir, &key) {
                    eprintln!("players: can't forget {key}: {err}");
                }
            });
        }
        let open = self.settings_page == Some(SettingsPage::Bluetooth);
        let ui = self.bluetooth.get_mut();
        if !open && ui.page.is_some() {
            // Left without B (HOME, another page): the page and its poller end here.
            ui.page = None;
            ui.seen.stale();
            return;
        }
        if let Some(page) = ui.page.as_mut() {
            page.event(e);
            if page.snap.is_some() {
                ui.seen.set(page.on());
            }
        }
    }

    /// Where the page's selection and switch stand: a change is what the menu sounds answer.
    pub(crate) fn bluetooth_row(&self) -> Option<(usize, bool, bool)> {
        self.bluetooth.page.as_ref().map(|p| (p.sel, p.on(), p.confirm_forget.is_some()))
    }

    /// Something moves on screen: work under way, the search counting down, or the adapter starting.
    pub(crate) fn bluetooth_animating(&self) -> bool {
        // Asked after every frame: never waits for the state read after the first frame (`startup::Later`).
        self.bluetooth
            .loaded()
            .and_then(|b| b.page.as_ref())
            .is_some_and(|p| p.busy.is_some() || p.searching.is_some() || p.is_starting() || p.waiting_for_adapter())
    }

    /// `--snapshot bluetooth[:off|:empty|:search|:found|:pairing|:connected|:error|:forget|:audio|:audio-off]` draws the
    /// page with the mock's devices; `audio` has the speaker paired and connected, its Low latency switch selected.
    pub(crate) fn bluetooth_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("bluetooth") else { return false };
        let mode = rest.trim_start_matches(':');
        let room: Vec<_> = bluetooth::demo_devices().into_iter().map(|d| d.device).collect();
        let (on, devices) = match mode {
            "off" => (false, Vec::new()),
            "empty" => (true, Vec::new()),
            _ => (true, room),
        };
        let mut devices = devices;
        if mode.starts_with("audio") {
            if let Some(d) = devices.iter_mut().find(|d| d.label() == "JBL Flip 5") {
                (d.paired, d.trusted, d.connected) = (true, true, true);
            }
        }
        let mut page = BluetoothPage::new();
        // As in the running app: no Low latency on the Brick's own Bluetooth.
        page.latency = (!brick_bluetooth()).then(Choices::default);
        if mode == "audio-off" {
            if let Some(c) = page.latency.as_mut() {
                c.set("A0:5A:5D:11:22:33", false);
            }
        }
        page.event(Event::Poll(Snapshot {
            on: Some(on),
            devices,
            error: None,
        }));
        let at = |page: &mut BluetoothPage, name: &str| {
            let i = page.shown.iter().position(|d| d.label() == name).unwrap_or(0);
            page.select(Row::Device(i));
        };
        match mode {
            "search" => {
                page.sel = 1;
                page.press(Button::East, Button::East, Button::South);
                page.searching = Instant::now().checked_sub(Duration::from_secs(4));
            }
            "pairing" => {
                at(&mut page, "8BitDo Ultimate 2C Wireless");
                page.press(Button::East, Button::East, Button::South);
                page.event(Event::Progress {
                    address: "00:00:5E:00:53:01".into(),
                    step: Step::Trusting,
                });
            }
            "connected" => {
                at(&mut page, "8BitDo Ultimate 2C Wireless");
                page.press(Button::East, Button::East, Button::South);
                page.event(Event::Paired {
                    address: "00:00:5E:00:53:01".into(),
                    result: Ok(()),
                });
            }
            "error" => {
                at(&mut page, "Pro Controller");
                page.press(Button::East, Button::East, Button::South);
                page.event(Event::Paired {
                    address: "98:B6:E9:12:34:56".into(),
                    result: Err(bluetooth::explain(Step::Pairing, "Failed to pair: org.bluez.Error.AuthenticationFailed")),
                });
            }
            "forget" => {
                at(&mut page, "Xbox Wireless Controller");
                page.press(Button::North, Button::East, Button::South);
            }
            "found" => at(&mut page, "8BitDo Ultimate 2C Wireless"),
            "audio" | "audio-off" => {
                if let Some(i) = page.shown.iter().position(|d| d.label() == "JBL Flip 5") {
                    page.select(Row::LowLatency(i));
                }
                if mode == "audio-off" {
                    page.event(Event::LowLatencySet {
                        address: "A0:5A:5D:11:22:33".into(),
                        on: false,
                        result: Ok(bt_latency::Outcome::Switched(Some("aac".into()))),
                    });
                }
            }
            _ => {}
        }
        self.bluetooth.page = Some(page);
        self.settings_page = Some(SettingsPage::Bluetooth);
        true
    }

    pub(crate) fn paint_bluetooth(&mut self, c: &mut Canvas) {
        let Some(page) = self.bluetooth.page.take() else { return };
        c.clear(pal().void);
        self.paint_bluetooth_list(c, &page);
        self.bluetooth.page = Some(page);
    }

    fn paint_bluetooth_list(&mut self, c: &mut Canvas, page: &BluetoothPage) {
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(58, 34), 34u32);
        self.sheet_header(c, "Bluetooth");
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let rows = page.rows();
        let list_bottom = pocket_ui::kit::hint_bar_top(c.h) - 16 - DETAILS_H;
        let visible = (((list_bottom - top) / row) as usize).max(3);
        let first = super::window_start(page.sel, visible, rows.len());
        if rows.len() > visible {
            let track = visible as i32 * row;
            pocket_ui::kit::scrollbar(c, top, track, first, visible, rows.len());
        }
        // Device names start after the place of the controller mark, so they line up whatever kind they are.
        let mark_w = 56;
        for (i, r) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let device = page.device(*r);
            // A device's own switch sits under its name, a step further in.
            let indent = match r {
                Row::Device(_) => mark_w,
                Row::LowLatency(_) => mark_w + 28,
                _ => 0,
            };
            let value = page.value(*r);
            // The selected switch between its ‹ ›: Left/Right switch it (0.5.1).
            let switch = matches!(r, Row::Switch | Row::LowLatency(_));
            let value = if i == page.sel && switch && !value.is_empty() { format!("‹ {value} ›") } else { value };
            let value_w = if value.is_empty() {
                0
            } else {
                self.text.width(Face::Body, font, &value) + 40
            };
            let name = page.label(*r);
            let name = self.text.fit(Face::Body, font, &name, right - pad - 2 * NU_BTN_PAD - indent - value_w);
            let selected = i == page.sel;
            let color = if selected { pal().ink } else { pal().text };
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
            }
            if device.is_some_and(|d| d.is_gamepad()) {
                gamepad_mark(c, pad + NU_BTN_PAD, y + row / 2, color, if selected { pal().select } else { pal().void });
            }
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD + indent, base, color, &name);
            let quiet = device.is_some_and(|d| !d.paired) && !matches!(&page.busy, Some(b) if b.address() == device.map(|d| d.address.as_str()));
            // Found devices say their kind quietly; on the selected row everything is ink.
            let fg = if selected { pal().ink } else if quiet { pal().dust } else { pal().text };
            pocket_ui::kit::row_value_in(c, &mut self.text, font, right - NU_BTN_PAD, base, &value, (fg, fg));
        }
        self.hits.list(page.sel, rows.len(), 0.0, row as f32);

        self.paint_bluetooth_details(c, page, list_bottom + 14);

        let mut hints = vec![("B", "Back"), ("A", page.a_hint())];
        if page.confirm_forget.is_some() {
            hints.push(("X", "Forget now"));
        } else if page.can_forget() {
            hints.push(("X", "Forget"));
        }
        let color = if page.confirm_forget.is_some() { pal().alert } else { pal().text };
        self.nu_foot(c, &hints, &page.describe(page.row()), color);
    }

    /// Below the list: what is going on, or what to do.
    fn paint_bluetooth_details(&mut self, c: &mut Canvas, page: &BluetoothPage, y0: i32) {
        let left = NU_PAD + NU_BTN_PAD;
        let width = c.w - NU_PAD - NU_BTN_PAD - left;
        c.rect(left, y0, width, 2, pal().spine);
        let dots = ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize);
        let name = |address: &str| {
            page.shown
                .iter()
                .find(|d| d.address == address)
                .map_or(address.to_string(), |d| d.label().to_string())
        };
        let mut y = y0 + 62;
        let mut headline = |app: &mut App, c: &mut Canvas, text: &str, color: u32| {
            let text = app.text.fit(Face::Title, 44, text, width);
            app.text.draw(c, Face::Title, 44, left, y, color, &text);
            y += 52;
        };
        let (lines, color): (Vec<String>, u32) = if let Some(a) = &page.confirm_forget {
            headline(self, c, &format!("Forget {}?", name(a)), pal().alert);
            (
                vec!["Press X again to forget it (controllers also release their player slot). Pair again later to reconnect. B cancels.".into()],
                pal().text,
            )
        } else if let Some(e) = &page.error {
            headline(self, c, "That did not work", pal().alert);
            (vec![e.clone()], pal().text)
        } else if let Some(busy) = &page.busy {
            match busy {
                Busy::Pairing { address, step } => {
                    headline(self, c, &format!("Pairing {}{dots}", name(address)), pal().chalk);
                    self.paint_pair_steps(c, left, y, *step);
                    y += 46;
                    (
                        vec!["Keep the device close and switched on. This takes up to half a minute.".into()],
                        pal().dust,
                    )
                }
                Busy::Switching(on) => {
                    headline(
                        self,
                        c,
                        &format!("{}{dots}", if *on { "Turning Bluetooth on" } else { "Turning Bluetooth off" }),
                        pal().dust,
                    );
                    (vec!["This takes a few seconds.".into()], pal().dust)
                }
                Busy::Connecting(a) => {
                    headline(self, c, &format!("Connecting {}{dots}", name(a)), pal().chalk);
                    (
                        vec!["If it does not connect, switch the device on (controllers: press the home button).".into()],
                        pal().dust,
                    )
                }
                Busy::Disconnecting(a) => {
                    headline(self, c, &format!("Disconnecting {}{dots}", name(a)), pal().chalk);
                    (Vec::new(), pal().dust)
                }
                Busy::Forgetting(a) => {
                    headline(self, c, &format!("Forgetting {}{dots}", name(a)), pal().chalk);
                    (Vec::new(), pal().dust)
                }
            }
        } else if let Some(since) = page.searching {
            let left_s = SEARCH_SECS.saturating_sub(since.elapsed().as_secs()).max(1);
            headline(self, c, &format!("Searching, {left_s} s left"), pal().chalk);
            (
                vec!["Put your device in pairing mode now. Controllers list first; pick yours and press A.".into()],
                pal().dust,
            )
        } else if let Some(n) = &page.notice {
            (vec![n.clone()], pal().chalk)
        } else if !page.on() {
            let off = page.snap.as_ref().is_some_and(|s| s.on.is_some());
            headline(
                self,
                c,
                if page.snap.is_none() {
                    "Looking"
                } else if off {
                    "Bluetooth is off"
                } else {
                    "No Bluetooth here"
                },
                pal().dust,
            );
            (vec!["Switch it on, or just select Search: that switches it on first.".into()], pal().dust)
        } else if page.is_starting() {
            let title = "Starting Bluetooth";
            headline(self, c, &format!("{title}{dots}"), pal().chalk);
            (
                vec!["Waiting for the Bluetooth adapter to get ready. This can take a few seconds after reboot.".into()],
                pal().dust,
            )
        } else if page.waiting_for_adapter() {
            let title = "Waiting for Bluetooth adapter";
            headline(self, c, &format!("{title}{dots}"), pal().chalk);
            (
                vec!["The Bluetooth chip is still starting up. This can take a few minutes after reboot on some handhelds. This screen updates by itself when it is ready.".into()],
                pal().dust,
            )
        } else if page.gave_up() {
            headline(self, c, "Bluetooth is not ready", pal().alert);
            (
                vec!["It did not get ready within 3 minutes. Select Search for devices to try again, or switch Bluetooth off and on.".into()],
                pal().text,
            )
        } else if let Some(e) = page.snap.as_ref().and_then(|s| s.error.as_ref()) {
            headline(self, c, "Bluetooth does not answer", pal().alert);
            (vec![bluetooth::explain(Step::Looking, e)], pal().dust)
        } else if page.shown.is_empty() {
            headline(self, c, "No devices found", pal().dust);
            (vec!["Put the device in pairing mode, then select Search for devices.".into()], pal().dust)
        } else if matches!(page.row(), Row::LowLatency(_)) {
            (vec!["On uses the quickest codec your headphones have: aptX Low Latency, aptX or SBC. Off lets them use their best codec for music, such as LDAC or AAC. Your choice is kept for each device.".into()], pal().dust)
        } else if brick_bluetooth() {
            (vec!["Wireless pads and headphones. Connected headphones take all audio and hand it back to the speaker on disconnect.".into()], pal().dust)
        } else if page.shown.iter().any(|d| !d.paired) {
            let hidden = match page.hidden {
                0 => String::new(),
                1 => " One device without a name is not shown.".into(),
                n => format!(" {n} devices without a name are not shown."),
            };
            (
                vec![format!(
                    "Pick the device and press A: it is paired, trusted and connected in one go.{hidden}"
                )],
                pal().dust,
            )
        } else {
            (
                vec![
                    "To pair a device, put it in pairing mode, then select Search:".into(),
                    "Xbox: hold the pair button on top until the Xbox button flashes fast.".into(),
                    "PlayStation: hold Share (Create on a DualSense) and PS until the light flashes.".into(),
                    "Switch Pro, 8BitDo and most others: hold the pair button for 3 seconds.".into(),
                ],
                pal().dust,
            )
        };
        let y_end = y0 + DETAILS_H - 12;
        // The good news reads larger, and on its own.
        let (face, px, step) = if page.notice.is_some() && page.error.is_none() && page.busy.is_none() && page.searching.is_none() {
            (Face::Title, 37, 46)
        } else {
            (Face::Body, 26, 34)
        };
        for l in &lines {
            let wrapped = self.text.wrap(face, px, l, width);
            // Lines of stacked Vietnamese marks stand taller (`Text::tall_extra`, 0 for Latin text).
            let step = step + self.text.tall_extra(face, px, &wrapped);
            for line in wrapped {
                if y > y_end {
                    return;
                }
                self.text.draw(c, face, px, left, y, color, &line);
                y += step;
            }
            y += 6;
        }
    }

    /// "Pair (done)  ›  Trust  ›  Connect": the step under way bright and underlined, the others quiet.
    fn paint_pair_steps(&mut self, c: &mut Canvas, x: i32, y: i32, now: Step) {
        let at = match now {
            Step::Looking | Step::Pairing => 0,
            Step::Trusting => 1,
            _ => 2,
        };
        let mut x = x;
        for (i, word) in ["Pair", "Trust", "Connect"].iter().enumerate() {
            if i > 0 {
                x += self.text.draw(c, Face::Body, 28, x, y, pal().dust, "   ›   ");
            }
            let w = self.text.draw(c, Face::Body, 28, x, y, if i == at { pal().text } else { pal().dust }, word);
            if i == at {
                c.rect(x, y + 8, w, 3, pal().text);
            }
            x += w;
            if i < at {
                x += self.text.draw(c, Face::Body, 28, x, y, pal().dust, " (done)");
            }
        }
    }
}

/// A small controller drawn in `color` at `x`, centred on `cy`; `bg` cuts out the d-pad and buttons.
fn gamepad_mark(c: &mut Canvas, x: i32, cy: i32, color: u32, bg: u32) {
    let (w, h) = (40, 22);
    pocket_ui::retro::pill(c, x, cy - h / 2, w, h, h / 2, color);
    // The grips.
    c.disc(x + 8, cy + 7, 8, color);
    c.disc(x + w - 8, cy + 7, 8, color);
    // D-pad and two buttons.
    c.rect(x + 6, cy - 2, 11, 4, bg);
    c.rect(x + 9, cy - 5, 4, 10, bg);
    c.disc(x + w - 13, cy - 1, 2, bg);
    c.disc(x + w - 8, cy - 4, 2, bg);
    c.disc(x + w - 8, cy + 2, 2, bg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_in_system_cfg() {
        assert!(enabled_in("wifi.enabled=1\ncontrollers.bluetooth.enabled=1\n"));
        assert!(!enabled_in("controllers.bluetooth.enabled=0\n"));
        assert!(!enabled_in("#controllers.bluetooth.enabled=1\n"));
        assert!(!enabled_in(""));
    }
}

#[cfg(test)]
mod file_source_tests {
    use super::*;
    #[test]
    fn file_source_rule_bluetooth_switch() {
        let d = tempfile::tempdir().unwrap(); let file = d.path().join("system.cfg");
        for (label, bytes) in crate::file_faults::faults(b"controllers.bluetooth.enabled=1\n") {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let on = enabled_file(&file);
            if label == "valid" { assert!(on); }
            if label == "missing" { assert!(!on); }
        }
    }
}
