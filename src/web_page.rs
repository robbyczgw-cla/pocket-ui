//! Settings > Connections > Web companion: the state of the page and what a press on it asks for. The App starts and stops the
//! server, makes pairing codes and revokes browsers (`app_web.rs`); painting is in the binary too. Nothing here
//! touches the system, so every path is a plain test.

use crate::pad::Button;
use crate::web::Prefs;

/// A row of the page, top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Row {
    Switch,
    Pair,
    Browsers,
    Tailnet,
}

pub const ROWS: [Row; 4] = [Row::Switch, Row::Pair, Row::Browsers, Row::Tailnet];

/// Android's rows: no Tailscale devices row. The Tailscale app's daemon answers no app, so the companion can't tell an
/// owner's device there and listens on the Wi-Fi only (`web::net::plan_android`): every browser pairs with the code.
pub const ROWS_ANDROID: [Row; 3] = [Row::Switch, Row::Pair, Row::Browsers];

/// A paired browser as the page lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Paired {
    pub id: String,
    pub name: String,
    /// "23 Oct".
    pub when: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum View {
    List,
    /// The pairing code and its QR code.
    Pairing,
    /// The paired browsers. A asks, A again revokes the selected one.
    Browsers { sel: usize, confirm: bool },
}

/// What a press asks the App to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Close,
    /// Save these choices; the server starts, stops or listens anew as they say.
    Save(Prefs),
    /// Make a pairing code and show it.
    StartPairing,
    /// The code is no longer shown: it can't be used any more.
    StopPairing,
    Revoke(String),
}

pub struct WebPage {
    pub transfer: Option<crate::web::transfer::Status>,
    pub transfer_wake: Option<std::time::Instant>,
    pub sel: usize,
    pub view: View,
    pub prefs: Prefs,
    pub browsers: Vec<Paired>,
    /// The code on screen while pairing.
    pub code: Option<String>,
    /// Seconds the code is still valid.
    pub code_left: u64,
    /// "http://pocket", once the server listens on the tailnet; the addresses it listens on.
    pub address: Option<String>,
    pub addresses: Vec<String>,
    /// Why it does not listen although it is on (port 80 taken).
    pub problem: Option<String>,
    /// The rows this platform shows: [`ROWS`], or [`ROWS_ANDROID`] in Android's handheld view.
    pub rows: &'static [Row],
}

/// The current file below the address. Fit the filename separately from
/// the destination and preserve the extension on long titles.
pub fn paint_transfer(c: &mut crate::gfx::Canvas, text: &mut crate::text::Text, s: &crate::web::transfer::Status, x: i32, y: i32, width: i32) -> i32 {
    use crate::{palette::pal, retro, text::Face, type_scale::line};
    let system = text.fit_name(Face::Body, 28, &s.system, width / 5);
    let right = x + width;
    let sw = text.width_plain(Face::Body, 28, &system);
    text.draw_name(c, Face::Body, 28, right - sw, y, pal().amber, &system);
    let name = if s.finished { crate::i18n::tr(&format!("Saved: {}", s.name)) } else { s.name.clone() };
    let space = width - sw - 30;
    let mut fitted = text.fit_name(Face::Body, 34, &name, space);
    if fitted != name {
        if let Some((stem, ext)) = name.rsplit_once('.').filter(|(_, ext)| ext.len() <= 8) {
            let tail = format!(".{ext}");
            let remaining = space - text.width_plain(Face::Body, 34, &tail);
            fitted = text.fit_name(Face::Body, 34, stem, remaining) + &tail;
        }
    }
    text.draw_name(c, Face::Body, 34, x, y, pal().text, &fitted);
    let bar = y + 22;
    let fraction = if s.finished { 1.0 } else { (s.bytes as f64 / s.total.max(1) as f64).min(1.0) };
    retro::pill(c, x, bar, width, 16, 8, pal().keycap);
    let filled = (fraction * width as f64).round() as i32;
    if filled > 0 { retro::pill(c, x, bar, filled.max(16), 16, 8, pal().amber); }
    let base = bar + 16 + line(28, 8);
    let amount = |bytes: u64| match bytes {
        0..=999 => format!("{bytes} B"),
        1000..=99999 => format!("{:.1} KB", bytes as f64 / 1000.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_000_000.0),
    };
    let (left, value) = if s.finished {
        (format!("Files saved: {}", s.saved), amount(s.total))
    } else {
        let received = if s.total < 100_000 { amount(s.bytes) } else { format!("{:.1}", s.bytes as f64 / 1_000_000.0) };
        let percent = (s.bytes * 100).checked_div(s.total).unwrap_or(0);
        (format!("{percent}%   {received} / {}", amount(s.total)), format!("{}/s", amount(s.per_second)))
    };
    let vw = text.width(Face::Body, 28, &value);
    let (font, left) = text.fit_sizes(Face::Body, &[28, 26, 24, 22], &left, width - vw - 20);
    text.draw(c, Face::Body, font, x, base, pal().chalk, &left);
    text.draw_right(c, Face::Body, 28, right, base, pal().text, &value);
    base + line(24, 12)
}

pub fn on_off(on: bool) -> &'static str {
    if on {
        "On"
    } else {
        "Off"
    }
}

impl WebPage {
    pub fn new(prefs: Prefs) -> WebPage {
        Self::new_in(prefs, crate::device::android_profile())
    }

    /// [`WebPage::new`] with the platform given (tests).
    pub fn new_in(prefs: Prefs, android: bool) -> WebPage {
        let rows: &'static [Row] = if android { &ROWS_ANDROID } else { &ROWS };
        WebPage { transfer: None, transfer_wake: None, sel: 0, view: View::List, prefs, browsers: Vec::new(), code: None, code_left: 0, address: None, addresses: Vec::new(), problem: None, rows }
    }

    pub fn row(&self) -> Row {
        self.rows[self.sel.min(self.rows.len() - 1)]
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        match self.view.clone() {
            View::List => self.press_list(b, confirm, cancel),
            View::Pairing => {
                if b == cancel || b == confirm {
                    self.view = View::List;
                    self.code = None;
                    return Action::StopPairing;
                }
                Action::Nothing
            }
            View::Browsers { sel, confirm: asked } => {
                let n = self.browsers.len();
                match b {
                    b if b == cancel => {
                        self.view = if asked { View::Browsers { sel, confirm: false } } else { View::List };
                        Action::Nothing
                    }
                    Button::Up if n > 0 => {
                        self.view = View::Browsers { sel: (sel + n - 1) % n, confirm: false };
                        Action::Nothing
                    }
                    Button::Down if n > 0 => {
                        self.view = View::Browsers { sel: (sel + 1) % n, confirm: false };
                        Action::Nothing
                    }
                    b if b == confirm && n > 0 => {
                        if !asked {
                            self.view = View::Browsers { sel, confirm: true };
                            return Action::Nothing;
                        }
                        let id = self.browsers[sel.min(n - 1)].id.clone();
                        self.browsers.retain(|p| p.id != id);
                        let left = self.browsers.len();
                        self.view = if left == 0 { View::List } else { View::Browsers { sel: sel.min(left - 1), confirm: false } };
                        Action::Revoke(id)
                    }
                    _ => Action::Nothing,
                }
            }
        }
    }

    fn press_list(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        let n = self.rows.len();
        match b {
            Button::Up => self.sel = (self.sel + n - 1) % n,
            Button::Down => self.sel = (self.sel + 1) % n,
            b if b == cancel => return Action::Close,
            b if b == confirm || b == Button::Left || b == Button::Right => {
                let toggle_only = b != confirm;
                match self.row() {
                    Row::Switch => {
                        self.prefs.enabled = !self.prefs.enabled;
                        return Action::Save(self.prefs);
                    }
                    Row::Tailnet => {
                        self.prefs.trust_tailnet = !self.prefs.trust_tailnet;
                        return Action::Save(self.prefs);
                    }
                    Row::Pair if !toggle_only && self.prefs.enabled => {
                        self.view = View::Pairing;
                        return Action::StartPairing;
                    }
                    Row::Browsers if !toggle_only && !self.browsers.is_empty() => self.view = View::Browsers { sel: 0, confirm: false },
                    _ => {}
                }
            }
            _ => {}
        }
        Action::Nothing
    }

    pub fn label(&self, row: Row) -> &'static str {
        match row {
            Row::Switch => "Web companion",
            Row::Pair => "Pair a browser",
            Row::Browsers => "Paired browsers",
            Row::Tailnet => "Your Tailscale devices",
        }
    }

    pub fn value(&self, row: Row) -> String {
        match row {
            Row::Switch => on_off(self.prefs.enabled).to_string(),
            Row::Pair => if self.prefs.enabled { ">" } else { "" }.to_string(),
            Row::Browsers if self.browsers.is_empty() => "None".to_string(),
            Row::Browsers => format!("{} >", self.browsers.len()),
            Row::Tailnet => if self.prefs.trust_tailnet { "Open" } else { "Code" }.to_string(),
        }
    }

    /// The line for the selected row, in the hint bar.
    pub fn describe(&self, row: Row) -> &'static str {
        match row {
            Row::Switch => companion_description(),
            Row::Pair if self.prefs.enabled => "Generate a one-time pairing code.",
            Row::Pair => "Switch the web companion on first.",
            Row::Browsers => "Paired browsers. Press A to revoke access.",
            Row::Tailnet if self.prefs.trust_tailnet => "Open: your Tailscale devices skip the code.",
            Row::Tailnet => "Code: every browser needs a pairing code.",
        }
    }
}

/// "23 Oct" for a Unix time (the device's time zone).
pub fn short_date(t: u64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    // SAFETY: localtime_r fills the zeroed struct from a valid time.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let tt = t as libc::time_t;
        libc::localtime_r(&tt, &mut tm);
        tm
    };
    format!("{} {}", tm.tm_mday, MONTHS[tm.tm_mon.clamp(0, 11) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn page() -> WebPage {
        WebPage::new_in(Prefs::default(), false)
    }

    /// Android's page has no Tailscale devices row: Up from the switch comes round to Paired browsers, and no press there
    /// changes who skips the code (nobody does on Android).
    #[test]
    fn android_has_no_tailscale_row_and_wraps_over_three() {
        let mut p = WebPage::new_in(Prefs::default(), true);
        assert!(!p.rows.contains(&Row::Tailnet));
        let labels: Vec<&str> = p.rows.iter().map(|r| p.label(*r)).collect();
        assert_eq!(labels, ["Web companion", "Pair a browser", "Paired browsers"]);
        p.press(Button::Up, A, B);
        assert_eq!(p.row(), Row::Browsers, "Up from the first row goes round to the last of three");
        for _ in 0..6 {
            p.press(Button::Down, A, B);
            assert_ne!(p.row(), Row::Tailnet);
            let was = p.prefs.trust_tailnet;
            p.press(Button::Right, A, B);
            assert_eq!(p.prefs.trust_tailnet, was);
        }
        let linux = page();
        assert_eq!(linux.rows.last(), Some(&Row::Tailnet), "Linux keeps the Tailscale devices row");
    }

    #[test]
    fn the_switch_saves_and_pairing_needs_it_on() {
        let mut p = page();
        assert_eq!(p.press(A, A, B), Action::Save(Prefs { enabled: true, ..Prefs::default() }));
        p.sel = 1;
        assert_eq!(p.press(A, A, B), Action::StartPairing);
        assert_eq!(p.view, View::Pairing);
        assert_eq!(p.press(B, A, B), Action::StopPairing, "closing the code makes it useless");
        p.prefs.enabled = false;
        assert_eq!(p.press(A, A, B), Action::Nothing, "no code while it is off");
        assert_eq!(p.view, View::List);
    }

    #[test]
    fn revoking_takes_two_presses() {
        let mut p = page();
        p.browsers = vec![Paired { id: "a1".into(), name: "Safari on iPhone".into(), when: "1 Oct".into() }, Paired { id: "b2".into(), name: "Chrome on Mac".into(), when: "2 Oct".into() }];
        p.sel = 2;
        p.press(A, A, B);
        assert_eq!(p.view, View::Browsers { sel: 0, confirm: false });
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.view, View::Browsers { sel: 1, confirm: true });
        assert_eq!(p.press(B, A, B), Action::Nothing, "B takes the question back");
        assert_eq!(p.view, View::Browsers { sel: 1, confirm: false });
        p.press(A, A, B);
        assert_eq!(p.press(A, A, B), Action::Revoke("b2".into()));
        assert_eq!(p.browsers.len(), 1);
        p.press(A, A, B);
        assert_eq!(p.press(A, A, B), Action::Revoke("a1".into()));
        assert_eq!(p.view, View::List, "the last one gone: back to the list");
    }

    #[test]
    fn every_row_has_words() {
        let p = page();
        let mut on = page();
        on.prefs = Prefs { enabled: true, trust_tailnet: false };
        for r in ROWS {
            assert!(!p.label(r).is_empty() && !p.describe(r).is_empty());
            // The line shares the bottom bar with the hints: longer ones are cut off on the screen.
            for d in [p.describe(r), on.describe(r)] {
                assert!(d.chars().count() <= 50, "{d}");
            }
        }
        assert_eq!(p.value(Row::Browsers), "None");
        assert_eq!(p.value(Row::Tailnet), "Open");
    }
}


/// What the companion can offer from this host.
pub fn companion_description() -> &'static str {
    if crate::device::darkos_port() {
        "Browse games and stats in any browser."
    } else {
        "Browse games, stats and uploads in any browser."
    }
}
