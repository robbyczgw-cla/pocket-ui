//! Part of the pocket-ui binary: the App's side of `pocket_ui::tailscale` and `pocket_ui::tailscale_page`.
//! Settings > Tailscale, the poller that keeps its status current, and the sign-in screen with its QR code.
//! Every call into the system runs through `tailscale::spawn`: the UI thread only hands work over and paints.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::tailscale::{self, Login, Prefs, Snapshot, State, Status, Tools};
use pocket_ui::tailscale_page::{Action, Event, Row, TailscalePage, View, rows};
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{App, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// How often the open page asks Tailscale how it is.
const POLL_EVERY: Duration = Duration::from_secs(2);

/// What the App keeps of Tailscale: the name chosen, the open page, and whether it was on the last time we looked.
pub(crate) struct TailscaleUi {
    prefs: Prefs,
    tools: Tools,
    page: Option<TailscalePage>,
    /// Shown in the Settings list without opening the page: the setting ROCKNIX starts it by, then what the page saw.
    on: bool,
    /// The last poll found a network that is not Wi-Fi (a cable): the status corner only reads Wi-Fi.
    wired: bool,
}

impl TailscaleUi {
    pub fn load(data_dir: &Path) -> TailscaleUi {
        let tools = Tools::default();
        let on = tailscale::switched_on(&tools);
        TailscaleUi {
            prefs: Prefs::load(data_dir),
            tools,
            page: None,
            on,
            wired: false,
        }
    }
}

/// A small number for what the page shows, for the haptics and sounds that answer a change.
fn view_kind(v: &View) -> u8 {
    match v {
        View::List => 0,
        View::Login { .. } => 1,
        View::Keyboard(..) => 2,
    }
}

/// The status panel's height and the step between its facts: the facts stand 40 px apart on a short screen (768 lines),
/// so the note under it clears the footer, and a step more than the type's own growth in Large (their values are
/// 37 px type, which grows past 40).
/// `lower`: how much further down than the design the state stands under its "Status" label (`App::tailscale_status`).
fn tailscale_panel(c: &Canvas, page: &TailscalePage, lower: i32) -> (i32, i32) {
    let snap = page.snap.clone().unwrap_or_default();
    let connected_rows = snap.status.as_ref().filter(|_| snap.state() == State::Connected).map_or(0, |s| if s.peers_total > 0 { 3 } else { 2 });
    let short = pocket_ui::kit::short_screen(c.h);
    let step = (if short { 40 } else { 50 }) + pocket_ui::type_scale::grow(37);
    ((if short { 96 } else { 104 }) + pocket_ui::type_scale::grow(44) + lower + connected_rows * step, step)
}

impl App {
    /// Text for the Settings list: "On >" / "Off >", and "No network yet >" while it is on but Wi-Fi is not joined.
    /// From memory only: the status corner's last read of Wi-Fi, and what the page last saw of a cable.
    pub(crate) fn tailscale_list_value(&self) -> String {
        let Some(t) = self.tailscale.shown() else { return ">".into() };
        let offline = t.on && !pocket_ui::status_corner::status().wifi && !t.wired;
        format!("{} >", if offline { tailscale::NO_NETWORK } else if t.on { "On" } else { "Off" })
    }

    pub(crate) fn open_tailscale(&mut self) -> Option<SettingsPage> {
        let page = TailscalePage::new(self.tailscale.get().prefs.hostname.clone());
        let (alive, proxy, tools) = (page.alive.clone(), self.proxy.clone(), self.tailscale.get().tools.clone());
        // The page asks now and then while it is open. `snapshot` is bounded by timeouts, and the UI never waits for it.
        std::thread::spawn(move || {
            while alive.load(Ordering::Relaxed) {
                let snap = tailscale::snapshot(&tools);
                let _ = proxy.send_event(UserEvent::Tailscale(Event::Poll(snap)));
                let until = Instant::now() + POLL_EVERY;
                while alive.load(Ordering::Relaxed) && Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
        self.tailscale.get_mut().page = Some(page);
        Some(SettingsPage::Tailscale)
    }

    fn send_tailscale(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, e: Event) {
        let _ = proxy.send_event(UserEvent::Tailscale(e));
    }

    pub(crate) fn tailscale_input(&mut self, b: Button) -> Option<SettingsPage> {
        let (proxy, tools) = (self.proxy.clone(), self.tailscale.get().tools.clone());
        let hostname = self.tailscale.get().prefs.hostname.clone();
        let Some(page) = self.tailscale.get_mut().page.as_mut() else {
            return Some(super::settings_back("Tailscale"));
        };
        let action = page.press(b, CONFIRM, CANCEL);
        match action {
            Action::Nothing => {}
            Action::Close => {
                self.tailscale.get_mut().page = None;
                return Some(super::settings_back("Tailscale"));
            }
            Action::SetEnabled(on) => {
                let tx = proxy.clone();
                tailscale::spawn(
                    "tailscale-switch",
                    move || {
                        if on {
                            tailscale::enable(&tools, hostname.as_deref())
                        } else {
                            tailscale::disable(&tools)
                        }
                    },
                    move |result| Self::send_tailscale(&tx, Event::Switched { on, result }),
                );
            }
            Action::StartLogin | Action::LoginWithKey(_) => {
                let key = if let Action::LoginWithKey(key) = &action { Some(key.clone()) } else { None };
                let cancel = page.cancel.clone();
                let tx = proxy.clone();
                tailscale::spawn(
                    "tailscale-login",
                    move || {
                        // Switching on first keeps "Sign in" one step: the service runs, then `tailscale up` asks for the login.
                        tailscale::enable(&tools, hostname.as_deref())?;
                        let url_tx = proxy.clone();
                        let login = Login {
                            hostname: hostname.as_deref(),
                            auth_key: key.as_deref(),
                        };
                        let result = tailscale::login(&tools, &login, &cancel, &mut |url| Self::send_tailscale(&url_tx, Event::LoginUrl(url)));
                        // The network went while it ran: that is the news, not a timeout or a dial error.
                        if result.as_ref().is_err_and(|e| e != "Cancelled") { tailscale::failed_offline(&tools, result) } else { result }
                    },
                    move |result| Self::send_tailscale(&tx, Event::LoginDone(result)),
                );
            }
            Action::Logout => {
                tailscale::spawn(
                    "tailscale-logout",
                    move || tailscale::failed_offline(&tools, tailscale::logout(&tools)),
                    move |result| Self::send_tailscale(&proxy, Event::LoggedOut(result)),
                );
            }
            Action::SetHostname(name) => {
                // While the service runs the new name is applied at once; otherwise it is used at the next sign-in.
                let running = page.on();
                let sent = name.clone();
                tailscale::spawn(
                    "tailscale-hostname",
                    move || if running { tailscale::set_hostname(&tools, &sent) } else { Ok(()) },
                    move |result| Self::send_tailscale(&proxy, Event::HostnameSet { name, result }),
                );
            }
        }
        Some(SettingsPage::Tailscale)
    }

    pub(crate) fn tailscale_event(&mut self, e: Event) {
        if let Event::HostnameSet { name, result: Ok(()) } = &e {
            self.tailscale.get_mut().prefs.hostname = Some(name.clone());
            self.tailscale.get().prefs.save(&self.data_dir);
        }
        if let Event::Poll(snap) = &e {
            // Online while the corner shows no Wi-Fi: a cable.
            self.tailscale.get_mut().wired = !snap.offline && !pocket_ui::status_corner::status().wifi;
        }
        if let Some(page) = self.tailscale.get_mut().page.as_mut() {
            page.event(e);
            // The page knows which poll to believe (a poll under way during a switch is not); the list shows what it shows.
            if page.snap.is_some() {
                self.tailscale.get_mut().on = page.on();
            }
        }
    }

    /// Where the page's selection and switch stand: a change is what the menu sounds answer.
    pub(crate) fn tailscale_row(&self) -> Option<(usize, bool, u8)> {
        self.tailscale.loaded()?.page.as_ref().map(|p| (p.sel, p.on(), view_kind(&p.view)))
    }

    /// Something moves on screen: the switch is working, or the sign-in waits for its address.
    pub(crate) fn tailscale_animating(&self) -> bool {
        // Asked after every frame: never waits for the state read after the first frame (`startup::Later`).
        self.tailscale
            .loaded()
            .and_then(|t| t.page.as_ref())
            .is_some_and(|p| p.busy.is_some() || matches!(p.view, View::Login { url: None, .. }))
    }

    /// `--snapshot tailscale[:off|:loggedout|:login|:connected|:busy|:key|:name|:error|:offline|:offline-loggedout|:offline-note]` draws the page with made-up data.
    pub(crate) fn tailscale_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("tailscale") else { return false };
        let mode = rest.trim_start_matches(':');
        let status = |json: &str| Some(Status::parse(json).expect("fixture"));
        let mut snap = Snapshot {
            installed: true,
            running: mode != "off" && !mode.is_empty(),
            boot: true,
            status: None,
            error: None,
            offline: mode.starts_with("offline"),
        };
        snap.status = match mode {
            // Offline: Tailscale still says Running, with its old address. That is what it does, and what must not show.
            "connected" | "busy" | "name" | "offline" => status(include_str!("fixtures/tailscale-status-running.json")),
            "loggedout" | "login" | "key" | "error" | "offline-loggedout" | "offline-note" => {
                status(include_str!("fixtures/tailscale-status-needslogin.json"))
            }
            _ => None,
        };
        let mut page = TailscalePage::new(None);
        // "opening": the page before its first poll has answered.
        if mode != "opening" {
            page.event(Event::Poll(snap));
        }
        match mode {
            "login" => {
                page.sel = 1;
                page.press(Button::East, Button::East, Button::South);
                page.event(Event::LoginUrl("https://login.tailscale.com/a/1b2c3d4e5f6a7b".into()));
            }
            "key" => {
                page.sel = 2;
                page.press(Button::East, Button::East, Button::South);
                if let View::Keyboard(_, kb) = &mut page.view {
                    kb.text = concat!("tsk", "ey-auth-kQ7xN2").into();
                }
            }
            "name" => {
                page.sel = 3;
                page.press(Button::East, Button::East, Button::South);
            }
            "offline-note" => {
                page.sel = 1;
                page.press(Button::East, Button::East, Button::South);
            }
            "busy" => page.busy = Some("Turning Tailscale on"),
            "error" => page.error = Some("Timed out".into()),
            _ => {}
        }
        self.tailscale.get_mut().page = Some(page);
        self.settings_page = Some(SettingsPage::Tailscale);
        true
    }

    pub(crate) fn paint_tailscale(&mut self, c: &mut Canvas) {
        let Some(page) = self.tailscale.get_mut().page.take() else { return };
        c.clear(pal().void);
        match &page.view {
            View::List => self.paint_tailscale_list(c, &page),
            View::Login { url, by_key } => self.paint_tailscale_login(c, url.as_deref(), *by_key),
            View::Keyboard(typing, kb) => {
                let heading = match typing {
                    pocket_ui::tailscale_page::Typing::AuthKey => "Auth key",
                    pocket_ui::tailscale_page::Typing::Hostname => "Name on your tailnet",
                };
                self.text.draw(c, Face::Title, 50, MARGIN, 110, pal().chalk, heading);
                let note = match typing {
                    pocket_ui::tailscale_page::Typing::AuthKey => "An auth key from Tailscale's admin console (Keys). Not saved on the Pocket.",
                    pocket_ui::tailscale_page::Typing::Hostname => "Letters, digits and hyphens. The Pocket will answer to this name on your other devices.",
                };
                pocket_ui::setup::paint_keyboard_noted(c, &mut self.text, kb, "Done", note);
                pocket_ui::setup::hints(
                    c,
                    &mut self.text,
                    &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", "Done")],
                );
            }
        }
        self.tailscale.get_mut().page = Some(page);
    }

    fn paint_tailscale_list(&mut self, c: &mut Canvas, page: &TailscalePage) {
        let (pad, font) = (NU_PAD, 34u32);
        self.sheet_header(c, "Tailscale");
        // The selected row's line and the hints first: what stands above them is fitted to where they start.
        let hints = [("B", "Back"), ("A", if page.row() == Row::Switch { "Change" } else { "Open" })];
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, &hints, page.describe(page.row()), 2, pal().text);
        let foot_top = pocket_ui::kit::footer_reserved_top(c.h, 2);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        // Rows give way a little before the status panel runs into the footer (Large text at 1024x768 with the three
        // facts of a connection): never below what a row of this type needs.
        let n = rows().len() as i32;
        let (full, floor) = (pocket_ui::type_scale::row(54, font), pocket_ui::type_scale::row(44, font));
        // The state under "Status" once per frame: the panel's height here and its paint below agree (a busy line's dots
        // move on every 400 ms).
        let status = self.tailscale_status(c, page);
        let panel_h = tailscale_panel(c, page, status.2).0;
        let row = ((foot_top + 8 - panel_h - 4 - top) / n).clamp(floor, full);
        for (i, r) in rows().iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let name = page.label(*r);
            if i == page.sel {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().text, name);
            }
            let value = self.text.fit(Face::Body, font, &page.value(*r), right - pad - 2 * NU_BTN_PAD - 420);
            // The selected switch between its ‹ ›: Left/Right switch it (0.5.1).
            let value = if i == page.sel && *r == pocket_ui::tailscale_page::Row::Switch { format!("‹ {value} ›") } else { value };
            pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &value, i == page.sel);
        }
        self.hits.list(page.sel, rows().len(), 0.0, row as f32);

        self.paint_tailscale_details(c, page, status, top + rows().len() as i32 * row + 14, foot_top);
    }

    /// The paragraphs of help that fit whole between the baseline `y` and `limit`, as (size, lines): all of them at the
    /// largest of `sizes` that holds them, else the first ones; none at all when not even the first fits. Help gives way
    /// before the rows do (docs/UI-SCHEME.md): a line cut in the middle is worse than a tip left out.
    fn help_that_fits(&mut self, paragraphs: &[(&str, u32)], sizes: &[u32], width: i32, y: i32, limit: i32) -> Option<(u32, Vec<Vec<String>>)> {
        for count in (1..=paragraphs.len()).rev() {
            for &px in sizes {
                let step = pocket_ui::type_scale::line(px, 8);
                let wrapped: Vec<Vec<String>> = paragraphs[..count].iter().map(|(p, _)| self.text.wrap_prose(Face::Body, px, p, width)).collect();
                let lines: i32 = wrapped.iter().map(|w| w.len() as i32).sum();
                let last = y + (lines - 1) * step + (count as i32 - 1) * 10;
                // The descenders of the last line and a little air stay clear of the footer.
                if last + 12 <= limit {
                    return Some((px, wrapped));
                }
            }
        }
        None
    }

    /// `help_that_fits`, drawn from the baseline `y` on; returns the baseline after it. With `required` and no room even
    /// for the first paragraph, that one is drawn at the least size as far as it goes, ending with "…".
    #[allow(clippy::too_many_arguments)]
    fn paint_tailscale_help(&mut self, c: &mut Canvas, help: &[(&str, u32)], sizes: &[u32], (x, width): (i32, i32), mut y: i32, limit: i32, required: bool) -> i32 {
        let Some((px, wrapped)) = self.help_that_fits(help, sizes, width, y, limit) else {
            if let (true, Some((first, colour))) = (required, help.first()) {
                let px = *sizes.last().unwrap_or(&22);
                return self.text.paragraph(c, Face::Body, px, (x, y), width, pocket_ui::type_scale::line(px, 8), limit, *colour, first);
            }
            return y;
        };
        for (lines, (_, colour)) in wrapped.iter().zip(help) {
            for line in lines {
                self.text.draw(c, Face::Body, px, x, y, *colour, line);
                y += pocket_ui::type_scale::line(px, 8);
            }
            y += 10;
        }
        y
    }

    /// Below the list: the status, and what to do or what the Pocket is called.
    /// The state the panel shows under "Status", its colour, how much lower than the design (44 px under the label,
    /// plus `cjk_rise`) it stands, and how far all of the panel's content moves down (`kit::state_panel_shift`).
    fn tailscale_status(&mut self, c: &Canvas, page: &TailscalePage) -> (String, u32, i32, i32) {
        let (left, right) = (NU_PAD + NU_BTN_PAD, c.w - NU_PAD - NU_BTN_PAD);
        let snap = page.snap.clone().unwrap_or_default();
        let (status, color) = match (&page.error, page.busy) {
            // Fitted at the size it is drawn at (it was fitted at 37 and drawn at 44: a long error ran past the panel).
            (Some(e), _) => (self.text.fit(Face::Title, 44, e, right - left), pal().alert),
            (None, Some(b)) => (format!("{b}{}", ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize)), pal().dust),
            (None, None) => {
                let line = if page.snap.is_some() { snap.status_line() } else { "Looking".to_string() };
                (
                    self.text.fit(Face::Title, 44, &line, right - left),
                    if snap.state() == State::Connected { pal().chalk } else { pal().dust },
                )
            }
        };
        let shown = self.text.translated(&status).to_string();
        let rise = self.text.cjk_rise(Face::Title, 44, &shown);
        let label = self.text.translated("Status").to_string();
        // With no design step it answers the ink's own reach plus air: the state keeps that air under "Status" too,
        // not only no overlap (Large text on 640x480 left them touching).
        let clear = self.text.step_under((Face::Body, 24, &label), (Face::Title, 44, &shown), 0, 8);
        let under = if pocket_ui::kit::short_screen(c.h) { 22 } else { 30 } + pocket_ui::type_scale::grow(44) - rise;
        let shift = pocket_ui::kit::state_panel_shift(&mut self.text, &label, under);
        (status, color, (clear - 44 - rise).max(0), shift)
    }

    fn paint_tailscale_details(&mut self, c: &mut Canvas, page: &TailscalePage, (status, color, lower, shift): (String, u32, i32, i32), y0: i32, limit: i32) {
        let left = NU_PAD + NU_BTN_PAD;
        let right = c.w - NU_PAD - NU_BTN_PAD;
        let snap = page.snap.clone().unwrap_or_default();
        // The state in a panel, as Performance & fan's readout (`kit::panel`): with the address, the name and the
        // devices while connected.
        let (panel_h, step) = tailscale_panel(c, page, lower);
        let short = pocket_ui::kit::short_screen(c.h);
        pocket_ui::kit::panel(c, NU_PAD, y0 - 10, c.w - 2 * NU_PAD, panel_h);
        // What follows the panel starts this far under it.
        let below = y0 - 10 + panel_h + if short { 24 } else { 40 };
        self.text.draw(c, Face::Body, 24, left, y0 + 20 + shift, pal().dust, "Status");
        // Hanzi, hangul and stacked marks stand taller than capitals, and the label's own reach below its line grows
        // with the type: the state goes down by what it needs to stay clear of "Status" (`Text::step_under`).
        let shown = self.text.translated(&status).to_string();
        let rise = self.text.cjk_rise(Face::Title, 44, &shown);
        self.text.draw(c, Face::Title, 44, left, y0 + 64 + rise + lower + shift, color, &status);

        let mut y = y0 + if short { 102 } else { 110 } + pocket_ui::type_scale::grow(44) + lower + shift;
        let status = snap.status.as_ref().filter(|_| snap.state() == State::Connected);
        if let Some(s) = status {
            // Wider on a wide screen's page, as its type is ("Dispositivos" in Large ran into its value), and as wide as the
            // widest label painted needs where the type grows past the design (Android's RG Rotate at the Brick's
            // millimetres: "Dispositivos" into "2 de 3 conectados", "Dirección" into the address in Retro).
            let labels = ["Address", "Name", "Devices"];
            let widest = labels.iter().map(|l| self.text.width(Face::Body, 26, l)).max().unwrap_or(0);
            let label_w = pocket_ui::type_scale::on_wide(190).max(widest + 24);
            let mut line = |app: &mut App, c: &mut Canvas, name: &str, value: &str| {
                app.text.draw(c, Face::Body, 26, left, y, pal().dust, name);
                let value = app.text.fit(Face::Title, 37, value, right - left - label_w);
                app.text.draw(c, Face::Title, 37, left + label_w, y + 2, pal().chalk, &value);
                y += step;
            };
            line(self, c, "Address", s.ipv4().unwrap_or("(none yet)"));
            line(self, c, "Name", if s.dns_name.is_empty() { &s.hostname } else { &s.dns_name });
            if s.peers_total > 0 {
                line(self, c, "Devices", &format!("{} of {} online", s.peers_online, s.peers_total));
            }
            // A tip: left out when it doesn't fit whole above the footer.
            let note = "Tailscale only sets up the network. To log in with SSH, switch on Remote access too.";
            self.paint_tailscale_help(c, &[(note, pal().dust)], &[24, 22], (left, right - left), below, limit, false);
            return;
        }
        y = below;
        // The service runs but does not answer: say what `tailscale` said, under the status.
        if let Some(e) = snap.error.as_ref().filter(|_| snap.state() == State::Starting) {
            let e = self.text.fit(Face::Body, 26, e, right - left);
            self.text.draw(c, Face::Body, 26, left, y, pal().alert, &e);
            y += 44;
        }
        let lines: &[&str] = match snap.state() {
            // Before the first answer only "Looking" stands there: nothing is known yet, not even that it is installed.
            _ if page.snap.is_none() => &[],
            State::NotInstalled => &["This system image has no Tailscale."],
            State::NoNetwork if pocket_ui::device::no_wifi_chip() => &[pocket_ui::device::NEEDS_NETWORK],
            State::NoNetwork => &["Tailscale connects once you're online. Connect to Wi-Fi or a hotspot in Settings › Connections."],
            State::LoggedOut => &["Select Sign in: a QR code appears. Scan it with your phone and approve this Pocket there."],
            State::WaitingForApproval => &["Approve this Pocket in the Tailscale admin console, then it connects by itself."],
            // No Wi-Fi chip: a USB network adapter can still bring it online, but nothing here promises Wi-Fi.
            _ if pocket_ui::device::no_wifi_chip() => &[
                "Tailscale connects this Pocket, your phone and PC in one private network.",
                pocket_ui::device::NEEDS_NETWORK,
            ],
            _ => &[
                "Tailscale connects this Pocket, your phone and PC in one private network over Wi-Fi or hotspot, anywhere.",
                "Switch it on, then sign in with a QR code. It stays on after a restart.",
            ],
        };
        // What a press could not do without a network (said calmly, in the page's own colour, not as an error) comes
        // first, then what the page is about; the last paragraphs give way when the footer is near.
        let mut help: Vec<(&str, u32)> = page.note.iter().map(|n| (*n, pal().text)).collect();
        help.extend(lines.iter().map(|l| (*l, pal().dust)));
        y = self.paint_tailscale_help(c, &help, &[26, 24, 22], (left, right - left), y, limit, true);
        // No network to reach the tailnet over: the small radio asleep under the words, aligned with them, when there
        // is room (`ui_art`; docs/DESIGN.md "Empty pages").
        if snap.state() == State::NoNetwork {
            let k = pocket_ui::ui_art::empty_scale(c.h);
            let (_, ah) = pocket_ui::ui_art::size(pocket_ui::ui_art::Art::Offline, k);
            let y = y + 24;
            if y + ah <= pocket_ui::kit::hint_bar_top(c.h) - 24 {
                pocket_ui::ui_art::paint(c, pocket_ui::ui_art::Art::Offline, left, y, k);
            }
        }
    }

    /// The sign-in screen: the address as a QR code, the same address as short text, and what to do.
    fn paint_tailscale_login(&mut self, c: &mut Canvas, url: Option<&str>, by_key: bool) {
        let pad = NU_PAD;
        self.sheet_header(c, "Sign in to Tailscale");
        let (left, top) = (pad + NU_BTN_PAD, pocket_ui::kit::header_bottom(c.h) + 30);
        let dots = ".".repeat(1 + (self.started.elapsed().as_millis() / 400 % 3) as usize);
        match url {
            Some(url) if !by_key => {
                // 520 px on 960 lines and more; under them (the Brick's 1024x768, painted natively with the same text
                // sizes) the Plus's share of the height: a fixed 520 left the words a third of the width, three of four
                // steps cut with "…".
                let steps = [
                    "1.  Open the camera on your phone.",
                    "2.  Point it at the code.",
                    "3.  Sign in and approve this Pocket.",
                ];
                let short = url.trim_start_matches("https://").trim_start_matches("http://");
                // Host on one line, the path on the next: the whole address is wider than the space left of the code.
                let (host, path) = short.split_once('/').map_or((short, String::new()), |(h, p)| (h, format!("/{p}")));
                let waiting = format!("Waiting for approval{dots}");
                let limit = pocket_ui::kit::hint_bar_top(c.h) - 16;
                // 520 px on 960 lines and more; under them (the Brick's 1024x768, painted natively with the same text
                // sizes) the Plus's share of the height: a fixed 520 left the words a third of the width, three of four
                // steps cut with "…". Smaller, 20 px at a time, while the words beside it run into the hint bar.
                let mut qr = if c.h < 960 { 520 * c.h / 960 } else { 520 };
                let (tx, out) = loop {
                    let tx = left + qr + 50;
                    let width = c.w - pad - NU_BTN_PAD - tx;
                    // (face, px, colour, text, baseline)
                    let mut out: Vec<(Face, u32, u32, String, i32)> = Vec::new();
                    let mut y = top + 40;
                    for s in steps {
                        // As it is where it fits (the Plus), else on two lines.
                        let lines = if self.text.width(Face::Body, 30, s) <= width { vec![s.to_string()] } else { self.text.wrap_prose_at_most(Face::Body, 30, s, width, 2) };
                        for (i, l) in lines.into_iter().enumerate() {
                            y += if i > 0 { pocket_ui::type_scale::line(30, 6) } else { 0 };
                            out.push((Face::Body, 30, pal().text, l, y));
                        }
                        // The steps grow with their type (Android's RG Rotate at the Brick's millimetres: the address's two
                        // lines ran into each other in Large); the same at the design's size.
                        y += 52 + pocket_ui::type_scale::grow(30);
                    }
                    y += 24;
                    let or_type = "Or type this address into a browser";
                    let lines = if self.text.width(Face::Body, 24, or_type) <= width { vec![or_type.to_string()] } else { self.text.wrap_prose_at_most(Face::Body, 24, or_type, width, 2) };
                    for (i, l) in lines.into_iter().enumerate() {
                        y += if i > 0 { pocket_ui::type_scale::line(24, 6) } else { 0 };
                        out.push((Face::Body, 24, pal().dust, l, y));
                    }
                    y += 52 + pocket_ui::type_scale::grow(33);
                    for line in [host, path.as_str()].into_iter().filter(|l| !l.is_empty()) {
                        out.push((Face::Title, 33, pal().chalk, self.text.fit(Face::Title, 33, line, width), y));
                        y += 44 + pocket_ui::type_scale::grow(33);
                    }
                    y += 30;
                    // On a second line when the words don't fit beside the code (German in Retro's letters at 1024x768).
                    for (i, line) in self.text.wrap_prose_at_most(Face::Body, 28, &waiting, width, 2).into_iter().enumerate() {
                        out.push((Face::Body, 28, pal().dust, line, y + i as i32 * (40 + pocket_ui::type_scale::grow(28))));
                    }
                    let bottom = out.last().map_or(y, |l| l.4) + pocket_ui::type_scale::px(28) as i32 / 3;
                    if bottom <= limit || qr <= 200 {
                        break (tx, out);
                    }
                    qr -= 20;
                };
                super::app_sync::paint_qr(c, left, top, qr, url);
                pocket_ui::shares::mark("tailscale-qr", left, top, qr, qr);
                for (face, px, colour, line, y) in out {
                    self.text.draw(c, face, px, tx, y, colour, &line);
                }
            }
            _ => {
                let msg = if by_key { "Signing in with the key" } else { "Getting the sign-in address" };
                self.text.draw(c, Face::Title, 44, left, top + 80, pal().chalk, &format!("{msg}{dots}"));
            }
        }
        self.nu_hints(c, &[("B", "Cancel")]);
    }
}

#[cfg(test)]
mod file_source_tests {
    use super::*;
    #[test]
    fn file_source_rule_tailscale_switch() {
        let d = tempfile::tempdir().unwrap(); let file = d.path().join("system.cfg");
        for (label, bytes) in crate::file_faults::faults(b"tailscale.up=1\n") {
            let _ = std::fs::remove_file(&file);
            if let Some(bytes) = bytes { std::fs::write(&file, bytes).unwrap(); }
            let on = tailscale::switched_on(&Tools { system_cfg: file.clone(), paperplane: None, ..Tools::default() });
            if label == "valid" { assert!(on); }
            if label == "missing" { assert!(!on); }
        }
    }
}
