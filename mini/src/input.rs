//! The Mini's buttons from evdev (`/dev/input/event0`, gpio-keys; more devices if the config says so). The key codes
//! are the ones the Miyoo firmware sends (matching Allium's table): the face buttons come as keyboard keys.
//! Codes that turn out different on the device are set in the config (`POCKET_MINI_KEYS`) without a new build. Read
//! with `libc::input_event`, so the 32-bit layout of the device and the 64-bit one of the host both work. No grab:
//! Allium's daemon reads the same device for volume, brightness, power and the lid.
//!
//! MENU belongs to Allium too: held with the arrows it sets volume and brightness. So MENU counts only when it is let
//! go without another button pressed meanwhile, and the arrows pressed while MENU is held do nothing here
//! (`MenuFilter`).

use std::os::fd::AsRawFd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L,
    R,
    L2,
    R2,
    Start,
    Select,
    Menu,
    Power,
}

/// The Miyoo key code of each button (linux/input-event-codes.h).
pub fn key_of(code: u16) -> Option<Key> {
    Some(match code {
        103 => Key::Up,
        108 => Key::Down,
        105 => Key::Left,
        106 => Key::Right,
        57 => Key::A,      // KEY_SPACE
        29 => Key::B,      // KEY_LEFTCTRL
        42 => Key::X,      // KEY_LEFTSHIFT
        56 => Key::Y,      // KEY_LEFTALT
        18 => Key::L,      // KEY_E
        20 => Key::R,      // KEY_T
        15 => Key::L2,     // KEY_TAB
        14 => Key::R2,     // KEY_BACKSPACE
        28 => Key::Start,  // KEY_ENTER
        97 => Key::Select, // KEY_RIGHTCTRL
        1 => Key::Menu,    // KEY_ESC
        116 => Key::Power,
        _ => return None,
    })
}

/// A button by its name as the config writes it (any case).
pub fn key_named(name: &str) -> Option<Key> {
    Some(match name.to_ascii_lowercase().as_str() {
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "a" => Key::A,
        "b" => Key::B,
        "x" => Key::X,
        "y" => Key::Y,
        "l" | "l1" => Key::L,
        "r" | "r1" => Key::R,
        "l2" => Key::L2,
        "r2" => Key::R2,
        "start" => Key::Start,
        "select" => Key::Select,
        "menu" => Key::Menu,
        "power" => Key::Power,
        _ => return None,
    })
}

const EV_KEY: u16 = 1;

/// The codes in use: the Miyoo table with the config's changes on top (a changed button no longer answers to its old
/// code, so two buttons never share one).
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    over: Vec<(u16, Key)>,
}

impl Keymap {
    pub fn new(over: &[(u16, Key)]) -> Self {
        Self { over: over.to_vec() }
    }

    pub fn key(&self, code: u16) -> Option<Key> {
        if let Some((_, k)) = self.over.iter().find(|(c, _)| *c == code) {
            return Some(*k);
        }
        let k = key_of(code)?;
        // The default code of a button that the config moved elsewhere means nothing now.
        (!self.over.iter().any(|(_, o)| *o == k)).then_some(k)
    }
}

/// A button event: pressed (1), held by the kernel's repeat (2) or let go (0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub key: Key,
    pub value: i32,
}

pub fn decode(map: &Keymap, ev: &libc::input_event) -> Option<Event> {
    (ev.type_ == EV_KEY && (0..=2).contains(&ev.value)).then(|| map.key(ev.code).map(|key| Event { key, value: ev.value })).flatten()
}

/// A press the shelf acts on: `held` when it is the kernel's repeat of a button held down (`Event::value` 2), which
/// only moves through lists, shelves and sliders (`ui::App::held_acts`), never presses a switch or a button again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub key: Key,
    pub held: bool,
}

/// Turns events into the presses the shelf acts on: presses and repeats, no releases; MENU only when let go alone (or
/// at once, `on_release = false`); nothing while MENU is held (Allium's volume and brightness); never POWER (Allium's).
#[derive(Clone, Debug)]
pub struct MenuFilter {
    pub on_release: bool,
    menu_down: bool,
    combo: bool,
    /// A button went to Allium while MENU was held (volume, brightness): its bar is on screen now (`Buttons::take_osd`).
    pub osd: bool,
}

impl MenuFilter {
    pub fn new(on_release: bool) -> Self {
        Self { on_release, menu_down: false, combo: false, osd: false }
    }

    pub fn feed(&mut self, e: Event) -> Option<Key> {
        self.feed_press(e).map(|p| p.key)
    }

    /// As `feed`, telling a held button's repeat from a press.
    pub fn feed_press(&mut self, e: Event) -> Option<Press> {
        let held = e.value == 2;
        let key = match (e.key, e.value) {
            (Key::Power, _) => None,
            (Key::Menu, 1) => {
                self.menu_down = true;
                self.combo = false;
                (!self.on_release).then_some(Key::Menu)
            }
            (Key::Menu, 0) => {
                let was = self.menu_down && !self.combo;
                self.menu_down = false;
                (self.on_release && was).then_some(Key::Menu)
            }
            (Key::Menu, _) => None,
            (_, 0) => None,
            (_, _) if self.menu_down => {
                self.combo = true;
                self.osd = true;
                None
            }
            (k, _) => Some(k),
        };
        key.map(|key| Press { key, held })
    }

    /// After a pause (Allium stopped us for sleep or the lid): whatever was held then is forgotten.
    pub fn reset(&mut self) {
        self.menu_down = false;
        self.combo = false;
    }
}

/// Coalesces a burst of unread evdev events so held-button scrolling stays responsive without queue lag or
/// overshoot on release:
/// - Every discrete press (`value == 1`) and release (`value == 0`) is preserved in order.
/// - Stale kernel repeats (`value == 2`) of a key that is released (`value == 0`) later in the same unread burst
///   (before any new press of that key) are dropped, so scrolling stops immediately when the button is let go.
/// - Consecutive repeats (`value == 2`) of the same key within a burst are collapsed to a single repeat, so a slow
///   frame never builds up an unbounded movement backlog.
pub fn coalesce_events(events: &[Event]) -> Vec<Event> {
    let mut out = Vec::with_capacity(events.len());
    for (i, &ev) in events.iter().enumerate() {
        if ev.value == 2 {
            let released_in_burst = events[i + 1..].iter().find(|e| e.key == ev.key && e.value != 2).is_some_and(|e| e.value == 0);
            if released_in_burst {
                continue;
            }
            if out.last().is_some_and(|prev: &Event| prev.key == ev.key && prev.value == 2) {
                continue;
            }
        }
        out.push(ev);
    }
    out
}

pub struct Buttons {
    files: Vec<(String, std::fs::File)>,
    pfds: Vec<libc::pollfd>,
    pub map: Keymap,
    pub filter: MenuFilter,
    pub trace: bool,
}

/// One raw event as read, for `pocket-mini keys` and the trace: device, type, code, value.
pub type Raw = (usize, u16, u16, i32);

impl Buttons {
    /// Opens every device of `paths` that opens; fails only when none does.
    pub fn open(paths: &[String], map: Keymap, menu_on_release: bool) -> std::io::Result<Self> {
        let mut files = Vec::new();
        let mut last = None;
        for p in paths {
            match std::fs::File::open(p) {
                Ok(f) => files.push((p.clone(), f)),
                Err(e) => {
                    crate::log(&format!("buttons: {p}: {e}"));
                    last = Some(e);
                }
            }
        }
        if files.is_empty() {
            return Err(last.unwrap_or_else(|| std::io::Error::other("no input device configured")));
        }
        let pfds = files.iter().map(|(_, f)| libc::pollfd { fd: f.as_raw_fd(), events: libc::POLLIN, revents: 0 }).collect();
        Ok(Self { files, pfds, map, filter: MenuFilter::new(menu_on_release), trace: false })
    }

    /// The buttons held right now (the kernel's key state, `EVIOCGKEY`): MENU held while pocket-ui mini starts as the
    /// home screen asks for Allium's list.
    pub fn held(&self) -> Vec<Key> {
        let mut out = Vec::new();
        for (_, f) in &self.files {
            let mut bits = [0u8; 96];
            // EVIOCGKEY(len) = _IOC(_IOC_READ, 'E', 0x18, len).
            let req = (2u32 << 30) | ((bits.len() as u32) << 16) | (0x45 << 8) | 0x18;
            // SAFETY: the buffer is as long as the request says.
            if unsafe { libc::ioctl(f.as_raw_fd(), req as _, bits.as_mut_ptr()) } < 0 {
                continue;
            }
            for code in 0..(bits.len() * 8) as u16 {
                if bits[code as usize / 8] & (1 << (code % 8)) != 0 {
                    if let Some(k) = self.map.key(code) {
                        out.push(k);
                    }
                }
            }
        }
        out
    }

    pub fn names(&self) -> Vec<String> {
        self.files.iter().map(|(p, _)| p.clone()).collect()
    }

    /// Waits up to `timeout_ms` (-1: for ever) for events on any device; the raw events that came (none on a timeout or
    /// a signal).
    pub fn wait_raw(&mut self, timeout_ms: i32) -> Vec<Raw> {
        let mut out = Vec::new();
        self.read_raw_into(timeout_ms, &mut out);
        out
    }

    fn read_raw_into(&mut self, timeout_ms: i32, out: &mut Vec<Raw>) -> bool {
        for p in &mut self.pfds {
            p.revents = 0;
        }
        // SAFETY: valid pollfds for the duration of the call.
        if unsafe { libc::poll(self.pfds.as_mut_ptr(), self.pfds.len() as _, timeout_ms) } <= 0 {
            return false;
        }
        let size = std::mem::size_of::<libc::input_event>();
        let mut buf = [0u8; 32 * 24];
        let cap = (buf.len() / size) * size;
        let mut got = false;
        for (i, p) in self.pfds.iter().enumerate() {
            if p.revents & libc::POLLIN == 0 {
                continue;
            }
            // SAFETY: reads into our stack buffer of `cap` bytes.
            let n = unsafe { libc::read(p.fd, buf.as_mut_ptr().cast(), cap) };
            if n <= 0 {
                continue;
            }
            got = true;
            for c in buf[..n as usize].chunks_exact(size) {
                // SAFETY: input_event is plain data and the chunk is exactly its size; read_unaligned avoids alignment assumptions.
                let ev: libc::input_event = unsafe { std::ptr::read_unaligned(c.as_ptr().cast()) };
                out.push((i, ev.type_, ev.code, ev.value));
            }
        }
        got
    }

    /// Waits up to `timeout_ms` for presses; drains any already-queued unread events, coalesces kernel repeats so
    /// held scrolling never lags or overshoots on release, and returns the presses the shelf acts on.
    pub fn wait(&mut self, timeout_ms: i32) -> Vec<Key> {
        self.wait_presses(timeout_ms).into_iter().map(|p| p.key).collect()
    }

    /// As `wait`, each with whether it is a held button's repeat (`Press::held`).
    pub fn wait_presses(&mut self, timeout_ms: i32) -> Vec<Press> {
        let mut raw = Vec::new();
        if !self.read_raw_into(timeout_ms, &mut raw) {
            return Vec::new();
        }
        // Drain any remaining unread events already buffered in the kernel without blocking (bounded to 8 reads).
        for _ in 0..8 {
            if !self.read_raw_into(0, &mut raw) {
                break;
            }
        }
        let mut decoded = Vec::with_capacity(raw.len());
        for (dev, t, code, value) in raw {
            // SAFETY: all-zero is a valid input_event.
            let mut ev: libc::input_event = unsafe { std::mem::zeroed() };
            ev.type_ = t;
            ev.code = code;
            ev.value = value;
            let e = decode(&self.map, &ev);
            if self.trace && t == EV_KEY {
                crate::log(&format!("key: dev={dev} code={code} value={value} -> {e:?}"));
            }
            // The volume keys (KEY_VOLUMEDOWN, KEY_VOLUMEUP) are alliumd's: its bar comes up.
            if t == EV_KEY && (code == 114 || code == 115) && value != 0 {
                self.filter.osd = true;
            }
            if let Some(e) = e {
                decoded.push(e);
            }
        }
        let mut keys = Vec::new();
        for e in coalesce_events(&decoded) {
            if let Some(p) = self.filter.feed_press(e) {
                keys.push(p);
            }
        }
        keys
    }

    /// Every button event already waiting (none: at once), presses, repeats and releases, into `out`; `raw` is a
    /// buffer kept by the caller (the built-in player calls this every frame and allocates nothing).
    pub fn poll_events(&mut self, raw: &mut Vec<Raw>, out: &mut Vec<Event>) {
        raw.clear();
        out.clear();
        for _ in 0..8 {
            if !self.read_raw_into(0, raw) {
                break;
            }
        }
        for &(dev, t, code, value) in raw.iter() {
            // SAFETY: all-zero is a valid input_event.
            let mut ev: libc::input_event = unsafe { std::mem::zeroed() };
            ev.type_ = t;
            ev.code = code;
            ev.value = value;
            let e = decode(&self.map, &ev);
            if self.trace && t == EV_KEY {
                crate::log(&format!("key: dev={dev} code={code} value={value} -> {e:?}"));
            }
            if let Some(e) = e {
                out.push(e);
            }
        }
    }

    /// Waits up to `timeout_ms` for any button event (none on a timeout or a signal).
    pub fn wait_any(&mut self, timeout_ms: i32) -> bool {
        for p in &mut self.pfds {
            p.revents = 0;
        }
        // SAFETY: valid pollfds for the duration of the call.
        unsafe { libc::poll(self.pfds.as_mut_ptr(), self.pfds.len() as _, timeout_ms) > 0 }
    }

    /// Whether Allium's volume or brightness bar came up since the last call. alliumd takes us for a program that
    /// repaints itself (our binary is not `.allium/bin/allium-launcher`), so it does not put back what
    /// its bar covered: the shell paints again once the bar is gone (main.rs).
    pub fn take_osd(&mut self) -> bool {
        std::mem::take(&mut self.filter.osd)
    }

    /// Drops what waits unread (presses made while we were stopped) and what was held.
    pub fn flush(&mut self) {
        while !self.wait_raw(0).is_empty() {}
        self.filter.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(code: u16, value: i32) -> libc::input_event {
        // SAFETY: all-zero is a valid input_event.
        let mut e: libc::input_event = unsafe { std::mem::zeroed() };
        e.type_ = EV_KEY;
        e.code = code;
        e.value = value;
        e
    }

    fn run(f: &mut MenuFilter, map: &Keymap, evs: &[(u16, i32)]) -> Vec<Key> {
        evs.iter().filter_map(|&(c, v)| decode(map, &ev(c, v)).and_then(|e| f.feed(e))).collect()
    }

    #[test]
    fn presses_and_repeats_count_releases_do_not() {
        let m = Keymap::default();
        let mut f = MenuFilter::new(true);
        assert_eq!(run(&mut f, &m, &[(57, 1), (57, 0), (106, 2), (999, 1)]), vec![Key::A, Key::Right]);
    }

    #[test]
    fn menu_alone_counts_when_let_go_menu_with_arrows_is_alliums() {
        let m = Keymap::default();
        let mut f = MenuFilter::new(true);
        // MENU tapped: one Menu, on release.
        assert_eq!(run(&mut f, &m, &[(1, 1)]), vec![]);
        assert_eq!(run(&mut f, &m, &[(1, 0)]), vec![Key::Menu]);
        // MENU + Right (volume up in Allium) twice: no Right, no Menu.
        assert_eq!(run(&mut f, &m, &[(1, 1), (106, 1), (106, 0), (106, 2), (1, 0)]), vec![]);
        assert!(std::mem::take(&mut f.osd), "Allium's bar is up: the shell paints again after it");
        // Then Right alone moves again; POWER never reaches the shelf.
        assert_eq!(run(&mut f, &m, &[(106, 1), (116, 1), (116, 0)]), vec![Key::Right]);
        // "press": MENU at once (the old behaviour), arrows while held still Allium's.
        let mut p = MenuFilter::new(false);
        assert_eq!(run(&mut p, &m, &[(1, 1), (105, 1), (1, 0)]), vec![Key::Menu]);
    }

    #[test]
    fn a_moved_button_answers_to_its_new_code_only() {
        let m = Keymap::new(&[(30, Key::A)]);
        assert_eq!(m.key(30), Some(Key::A));
        assert_eq!(m.key(57), None);
        assert_eq!(m.key(29), Some(Key::B));
    }

    #[test]
    fn coalesce_events_drops_stale_repeats_on_release_and_collapses_backlog() {
        let e = |key: Key, value: i32| Event { key, value };
        // Discrete rapid double-tap: both presses preserved.
        let taps = [e(Key::Right, 1), e(Key::Right, 0), e(Key::Right, 1), e(Key::Right, 0)];
        let mut f = MenuFilter::new(true);
        let got: Vec<Key> = coalesce_events(&taps).into_iter().filter_map(|ev| f.feed(ev)).collect();
        assert_eq!(got, vec![Key::Right, Key::Right]);

        // Held button while a frame was slow: 5 repeats collapse into 1 smooth step (no queue lag).
        let backlog = [e(Key::Right, 2); 5];
        let mut f = MenuFilter::new(true);
        let got: Vec<Key> = coalesce_events(&backlog).into_iter().filter_map(|ev| f.feed(ev)).collect();
        assert_eq!(got, vec![Key::Right]);

        // Held button released inside the same unread burst: stale repeats before release are dropped (zero overshoot).
        let released = [e(Key::Right, 1), e(Key::Right, 2), e(Key::Right, 2), e(Key::Right, 2), e(Key::Right, 0)];
        let mut f = MenuFilter::new(true);
        let got: Vec<Key> = coalesce_events(&released).into_iter().filter_map(|ev| f.feed(ev)).collect();
        assert_eq!(got, vec![Key::Right]);

        // Trailing repeats + release + immediate opposite direction: stops right immediately and moves left.
        let reverse = [e(Key::Right, 2), e(Key::Right, 2), e(Key::Right, 0), e(Key::Left, 1)];
        let mut f = MenuFilter::new(true);
        let got: Vec<Key> = coalesce_events(&reverse).into_iter().filter_map(|ev| f.feed(ev)).collect();
        assert_eq!(got, vec![Key::Left]);

        // MENU + arrows combo still suppresses MENU and marks OSD.
        let combo = [e(Key::Menu, 1), e(Key::Right, 1), e(Key::Right, 2), e(Key::Right, 0), e(Key::Menu, 0)];
        let mut f = MenuFilter::new(true);
        let got: Vec<Key> = coalesce_events(&combo).into_iter().filter_map(|ev| f.feed(ev)).collect();
        assert_eq!(got, vec![]);
        assert!(f.osd);
    }
}
