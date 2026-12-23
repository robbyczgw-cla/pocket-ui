//! TV mode: the handheld view on Android TV and Google TV (docs/ANDROID-TV.md).
//!
//! Android says the app runs on a TV (`UiModeManager`'s television mode, `HandheldActivity.isTelevision`); then this
//! module's flag is on for the whole process (`set`), and:
//! - every frame keeps a **safe area** of 5 % on each edge (`safe_size`): the page is laid out on the inner 1728x972 of a
//!   1080p TV and the Android surface puts it in the middle, its edge pixels drawn out to the screen's edge
//!   (`native_surface`), so a TV that cuts the picture's edge (overscan) cuts nothing of a page;
//! - small type is a little larger (`type_scale`, the Brick's floor: a note's 21 px is 25), as Android TV's own minimum
//!   asks from three metres;
//! - a remote's keys are buttons (`remote_button`): Menu, Info, Play/Pause, the channel keys and Guide;
//! - **holding OK** (the remote's centre key, never a pad's A) opens a small sheet of the buttons a five-key remote lacks,
//!   read from the hint bar on screen (`Sheet`): Settings, Quick settings, Details and the rest are one hold away;
//! - Android's Home app row, the brightness and Run in background go (`TV_HIDES`, `system_ctl::brightness_available`).
//!
//! Off on every handheld and on Linux. `POCKETUI_TV=1` turns it on for snapshots and tests on Linux.

use crate::pad::Button;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

static ON: AtomicBool = AtomicBool::new(false);
static FROM_ENV: std::sync::Once = std::sync::Once::new();

/// The env switch for snapshots and tests (`POCKETUI_TV=1`).
pub const ENV: &str = "POCKETUI_TV";

thread_local! {
    /// A test's own answer (`for_this_thread`): tests run side by side, the process's flag would reach the others.
    static THIS_THREAD: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// TV mode is on (Android said television, or `POCKETUI_TV=1`).
pub fn on() -> bool {
    if let Some(on) = THIS_THREAD.with(|t| t.get()) {
        return on;
    }
    FROM_ENV.call_once(|| {
        if std::env::var_os(ENV).is_some_and(|v| v == "1") {
            ON.store(true, Ordering::Relaxed);
        }
    });
    ON.load(Ordering::Relaxed)
}

/// Android's answer at the view's start (`app_android`): the app runs on a TV.
pub fn set(tv: bool) {
    FROM_ENV.call_once(|| {});
    ON.store(tv, Ordering::Relaxed);
}

/// TV mode on or off for this thread only, until the guard goes (tests, as `i18n::for_this_thread`).
pub fn for_this_thread(on: bool) -> ThreadTv {
    ThreadTv(THIS_THREAD.with(|t| t.replace(Some(on))))
}

/// `for_this_thread`'s guard: the thread's earlier answer comes back with it.
pub struct ThreadTv(Option<bool>);

impl Drop for ThreadTv {
    fn drop(&mut self) {
        THIS_THREAD.with(|t| t.set(self.0));
    }
}

/// Settings pages and rows a TV has no use for (`device::hides`): Android TV keeps its own Home screen (Google TV lets no
/// other app be it), a TV has no battery to spare from optimisation, and an Android TV box is already a TV (no handheld dock toggle).
pub const TV_HIDES: &[&str] = &["android_home", "android_background", "dock_mode"];

/// The safe area's margin on each edge, in percent of the screen's width and height: Android TV's design guide keeps
/// everything that matters 5 % in from every edge (48 dp of 960 and 27 dp of 540).
pub const SAFE_PERCENT: u8 = 5;

static SAFE: AtomicU8 = AtomicU8::new(SAFE_PERCENT);

#[cfg(not(test))]
static DOCK_SAFE: AtomicU8 = AtomicU8::new(0);
#[cfg(test)]
thread_local! {
    static DOCK_SAFE: AtomicU8 = const { AtomicU8::new(0) };
}

/// Sets the Auto-Dock overscan safe margin (0, 3, or 5 percent per edge) applied while docked to a TV.
pub fn set_dock_safe_margin(percent: u8) {
    let clamped = percent.min(10);
    #[cfg(not(test))]
    DOCK_SAFE.store(clamped, Ordering::Relaxed);
    #[cfg(test)]
    DOCK_SAFE.with(|d| d.store(clamped, Ordering::Relaxed));
}

/// The active Auto-Dock safe margin in percent (`0` when handheld or disabled).
pub fn dock_safe_margin() -> u8 {
    #[cfg(not(test))]
    return DOCK_SAFE.load(Ordering::Relaxed);
    #[cfg(test)]
    DOCK_SAFE.with(|d| d.load(Ordering::Relaxed))
}

/// The margin in use: `SAFE_PERCENT`, or `POCKETUI_TV_SAFE` (0 to 10) for a TV that shows its whole picture.
pub fn safe_percent() -> u8 {
    static READ: std::sync::Once = std::sync::Once::new();
    READ.call_once(|| {
        if let Some(p) = std::env::var("POCKETUI_TV_SAFE").ok().and_then(|v| v.trim().parse::<u8>().ok()) {
            SAFE.store(p.min(10), Ordering::Relaxed);
        }
    });
    SAFE.load(Ordering::Relaxed)
}

static WINDOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The window's size as the App last laid a page out from it (`main.rs` `page_size`): the surface puts the safe area's
/// canvas in its middle at this size, also after the window changed size in place.
pub fn note_window(w: u32, h: u32) {
    WINDOW.store(u64::from(w) << 32 | u64::from(h), Ordering::Relaxed);
}

/// `note_window`'s size; None before the first page.
pub fn window() -> Option<(u32, u32)> {
    let v = WINDOW.load(Ordering::Relaxed);
    (v != 0).then_some(((v >> 32) as u32, v as u32))
}

/// The size the page is laid out on in a window of `w` x `h`: the whole window, on a TV its safe area's inner
/// rectangle (`inset`), or while docked to a TV the configured Auto-Dock safe margin (`dock_safe_margin`).
pub fn safe_size(w: u32, h: u32) -> (u32, u32) {
    let margin = if on() {
        safe_percent()
    } else {
        dock_safe_margin()
    };
    if margin == 0 {
        return (w, h);
    }
    let (x, y) = inset(w, h, margin);
    (w - 2 * x, h - 2 * y)
}

/// The margin `(x, y)` on each edge of a `w` x `h` screen for `percent`: even numbers of pixels (a 2:1 scaled frame keeps
/// whole source pixels), never more than a quarter of the screen. 1920x1080 at 5 %: 96 and 54, an inner 1728x972 of the
/// same 16:9; 3840x2160: 192 and 108.
pub fn inset(w: u32, h: u32, percent: u8) -> (u32, u32) {
    let p = u32::from(percent.min(25));
    let even = |n: u32| (n * p / 100) & !1;
    (even(w), even(h))
}

/// A remote's own keys (Android's `KeyEvent.KEYCODE_*`) as the buttons they stand for. The D-pad, OK (23, `pad::android`)
/// and Back (4, the Activity's `nativeBack`) are there already; Enter (66) is winit's Enter.
pub fn remote_button(key: i32) -> Option<Button> {
    Some(match key {
        // Menu and Info: the game's details (X on the shelf).
        82 | 165 => Button::North,
        // Play/Pause: START (Settings on the shelf, the game's own page under it).
        85 | 126 | 127 => Button::Start,
        // Channel and track keys: L1 and R1 (the shelf's pages).
        166 | 87 | 90 => Button::R1,
        167 | 88 | 89 => Button::L1,
        // Guide: HOME, the quick settings (Android TV keeps its Home key).
        172 => Button::Mode,
        _ => return None,
    })
}

/// A remote's OK: the D-pad's centre (23) and Enter (66, some remotes and keyboards). A pad's A is BUTTON_A (96).
pub fn is_remote_ok(key: i32) -> bool {
    matches!(key, 23 | 66)
}

/// Held this long, OK opens the sheet instead of being A (Android's own long press is 500 ms).
pub const HOLD: Duration = Duration::from_millis(500);

/// What OK's press and release mean (`Hold`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ok {
    /// Nothing yet: OK is down, it may become a hold.
    Wait,
    /// A short press: A, pressed and released.
    Press,
    /// Held: the sheet opens (once per hold).
    Sheet,
    /// The release of a hold that opened the sheet: nothing.
    Nothing,
}

/// OK of a remote, short or held. Android repeats a key only once it is held past its long-press time (the key repeat
/// timeout, 400 to 500 ms; `adb shell input keyevent --longpress` sends that repeat at once) and winit hands those on as
/// repeats: the first repeat is the hold. Without repeats (a remote that sends none) the release tells, past `HOLD`.
#[derive(Debug, Default)]
pub struct Hold {
    down: Option<Instant>,
    opened: bool,
}

impl Hold {
    /// Nothing held.
    pub const fn new() -> Hold {
        Hold { down: None, opened: false }
    }

    /// OK went down (`repeat`: Android's repeat of a held key) at `now`.
    pub fn press(&mut self, repeat: bool, now: Instant) -> Ok {
        match self.down {
            None => {
                self.down = Some(now);
                self.opened = false;
                Ok::Wait
            }
            Some(_) if repeat && !self.opened => {
                self.opened = true;
                Ok::Sheet
            }
            // A new press while one was down: its release never came (the view was away). This press starts anew.
            Some(_) if !repeat => {
                self.down = Some(now);
                self.opened = false;
                Ok::Wait
            }
            Some(_) => Ok::Wait,
        }
    }

    /// OK came up at `now`.
    pub fn release(&mut self, now: Instant) -> Ok {
        let Some(at) = self.down.take() else { return Ok::Nothing };
        if std::mem::take(&mut self.opened) {
            Ok::Nothing
        } else if now.duration_since(at) >= HOLD {
            Ok::Sheet
        } else {
            Ok::Press
        }
    }
}

/// A hint's key as the button it names, for the sheet: the face and shoulder buttons, START, SELECT and HOME. A, B and the
/// D-pad are on every remote and never in the sheet.
pub fn sheet_button(key: &str) -> Option<Button> {
    Some(match key {
        "X" => Button::North,
        "Y" => Button::West,
        "START" => Button::Start,
        "SELECT" => Button::Select,
        "HOME" => Button::Mode,
        "L1" => Button::L1,
        "R1" => Button::R1,
        "L2" => Button::L2,
        "R2" => Button::R2,
        _ => return None,
    })
}

/// The rows a hint's key gives the sheet: one for a single key (`sheet_button`), one per shoulder for a pair the bar
/// names together ("L1 R1 Scroll", "L1/R1 Pages": before 0.9, Play History's week, month and year and a zoomed manual's
/// pages were out of a remote's reach). A pair with a key the remote has (the D-pad's "< >") gives none.
pub fn sheet_keys(key: &str) -> Vec<(&str, Button)> {
    if let Some(b) = sheet_button(key) {
        return vec![(key, b)];
    }
    let parts: Vec<&str> = key.split([' ', '/']).filter(|p| !p.is_empty()).collect();
    let buttons: Vec<Option<Button>> = parts.iter().map(|p| sheet_button(p)).collect();
    if parts.len() > 1 && buttons.iter().all(Option::is_some) {
        parts.into_iter().zip(buttons.into_iter().flatten()).collect()
    } else {
        Vec::new()
    }
}

/// One row of the sheet: the key as the hint bar shows it, its word, and the button a choice presses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub label: String,
    pub button: Button,
}

thread_local! {
    /// The hints of the last bar painted on this thread (`kit::paint_bar`), kept only in TV mode.
    static LAST_BAR: std::cell::RefCell<Vec<Entry>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The hint bar just painted (`kit::paint_bar`, every bar of every page): in TV mode its keys the remote lacks are kept for
/// the sheet; the last bar of a frame is the one in front (an overlay's bar is painted after its page's). Nothing is kept
/// off TV mode.
pub fn note_bar(hints: &[(&str, &str)]) {
    if !on() {
        return;
    }
    LAST_BAR.with(|b| {
        let mut b = b.borrow_mut();
        b.clear();
        for &(key, label) in hints {
            for (key, button) in sheet_keys(key) {
                if !b.iter().any(|e| e.button == button) {
                    b.push(Entry { key: key.to_string(), label: label.to_string(), button });
                }
            }
        }
    });
}

/// A notice took the bar away (`kit::HintsHidden`): nothing of the page behind it is offered.
pub fn note_no_bar() {
    if on() {
        LAST_BAR.with(|b| b.borrow_mut().clear());
    }
}

/// What the last bar offered that a remote can't press.
pub fn last_bar() -> Vec<Entry> {
    LAST_BAR.with(|b| b.borrow().clone())
}

/// The sheet held OK opens: the buttons of the bar on screen a five-key remote lacks, one row each, and always Quick
/// settings (HOME) where the bar doesn't name it. Up/Down choose, OK presses the row's button, Back closes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet {
    pub entries: Vec<Entry>,
    pub sel: usize,
}

/// The sheet's own row for the quick settings, when the page's bar doesn't name HOME.
pub const QUICK_LABEL: &str = "Quick settings";

/// What a button does on the open sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetOut {
    /// Stays open (a move, or a button it ignores).
    Stay,
    /// Closes, nothing pressed.
    Close,
    /// Closes and presses this button for the page behind it.
    Press(Button),
}

impl Sheet {
    /// The sheet for `bar` (`last_bar`).
    pub fn new(bar: Vec<Entry>) -> Sheet {
        let mut entries = bar;
        if !entries.iter().any(|e| e.button == Button::Mode) {
            entries.push(Entry { key: "HOME".into(), label: QUICK_LABEL.into(), button: Button::Mode });
        }
        Sheet { entries, sel: 0 }
    }

    /// A pressed button (`confirm` and `cancel` are the App's A and B).
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> SheetOut {
        let n = self.entries.len();
        match b {
            _ if n == 0 => SheetOut::Close,
            Button::Up => {
                self.sel = (self.sel + n - 1) % n;
                SheetOut::Stay
            }
            Button::Down => {
                self.sel = (self.sel + 1) % n;
                SheetOut::Stay
            }
            b if b == confirm => SheetOut::Press(self.entries[self.sel.min(n - 1)].button),
            b if b == cancel => SheetOut::Close,
            // A pad's own button for a row (X on a Bluetooth pad) does what the row does.
            b => match self.entries.iter().find(|e| e.button == b) {
                Some(e) => SheetOut::Press(e.button),
                None => SheetOut::Stay,
            },
        }
    }
}

/// The hint the bar adds on a TV while a remote is in use: hold OK for the rest.
pub const HOLD_HINT: (&str, &str) = ("Hold OK", "More");

/// A remote was the last thing pressed (OK, Enter, a media key), not a pad's button: the bar names held OK. A TV starts so.
static REMOTE: AtomicBool = AtomicBool::new(true);

/// A key arrived (`KeyEvent.KEYCODE_*`): a pad's button (96 to 110) says a pad is in use, a remote's own key a remote. The
/// D-pad (19 to 22) comes from both and says nothing.
pub fn note_key(key: i32) {
    if (96..=110).contains(&key) {
        REMOTE.store(false, Ordering::Relaxed);
    } else if is_remote_ok(key) || remote_button(key).is_some() {
        REMOTE.store(true, Ordering::Relaxed);
    }
}

/// A remote is in use (`note_key`).
pub fn remote_in_use() -> bool {
    REMOTE.load(Ordering::Relaxed)
}

/// The bar as a remote's user sees it: where it names a key the remote lacks, `HOLD_HINT` comes in HOME's place (the quick
/// settings are the sheet's last row), or first when HOME isn't there. With a pad in use, or nothing to hold for, the bar
/// stays as it is.
pub fn bar_for_remote<'a>(hints: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    bar_for(hints, remote_in_use())
}

fn bar_for<'a>(hints: &[(&'a str, &'a str)], remote: bool) -> Vec<(&'a str, &'a str)> {
    if !remote || !hints.iter().any(|(k, _)| !sheet_keys(k).is_empty()) {
        return hints.to_vec();
    }
    if hints.iter().any(|(k, _)| *k == "HOME") {
        return hints.iter().map(|&h| if h.0 == "HOME" { HOLD_HINT } else { h }).collect();
    }
    std::iter::once(HOLD_HINT).chain(hints.iter().copied()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_safe_area_keeps_five_percent_and_sixteen_by_nine() {
        assert_eq!(inset(1920, 1080, 5), (96, 54));
        assert_eq!(inset(3840, 2160, 5), (192, 108));
        assert_eq!(inset(1280, 720, 5), (64, 36));
        assert_eq!(inset(1920, 1080, 0), (0, 0));
        assert_eq!(inset(1920, 1080, 3), (56, 32), "even pixels");
        // 1728x972 is exactly 16:9 and still a wide page (`type_scale::WIDE_FROM`).
        let (x, y) = inset(1920, 1080, 5);
        let (w, h) = (1920 - 2 * x, 1080 - 2 * y);
        assert_eq!((w, h), (1728, 972));
        assert_eq!(w * 9, h * 16);
        assert!(w as i32 >= crate::type_scale::WIDE_FROM);
        for (w, h) in [(1, 1), (2, 2), (640, 480), (7680, 4320)] {
            let (x, y) = inset(w, h, 99);
            assert!(x * 4 <= w && y * 4 <= h, "never more than a quarter: {w}x{h}");
        }
    }

    #[test]
    fn a_short_ok_is_a_and_a_held_one_opens_the_sheet_once() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut h = Hold::default();
        assert_eq!(h.press(false, t), Ok::Wait);
        assert_eq!(h.release(ms(120)), Ok::Press, "a click is A");
        // Held: Android's repeats; the first opens the sheet, the later ones and the release do nothing.
        assert_eq!(h.press(false, ms(1000)), Ok::Wait);
        assert_eq!(h.press(true, ms(1450)), Ok::Sheet, "Android's first repeat is its long press");
        assert_eq!(h.press(true, ms(1560)), Ok::Wait);
        assert_eq!(h.release(ms(1700)), Ok::Nothing);
        // No repeats came (adb's long press, a slow remote): the release tells.
        assert_eq!(h.press(false, ms(3000)), Ok::Wait);
        assert_eq!(h.release(ms(3600)), Ok::Sheet);
        // A release without a press (the key was down before the view came) is nothing.
        assert_eq!(h.release(ms(4000)), Ok::Nothing);
        // A press whose release never came (the view went away while OK was down): the next click is still A.
        assert_eq!(h.press(false, ms(5000)), Ok::Wait);
        assert_eq!(h.press(false, ms(9000)), Ok::Wait);
        assert_eq!(h.release(ms(9100)), Ok::Press);
    }

    #[test]
    fn remote_keys_are_the_buttons_their_names_say() {
        assert_eq!(remote_button(82), Some(Button::North), "Menu");
        assert_eq!(remote_button(85), Some(Button::Start), "Play/Pause");
        assert_eq!(remote_button(166), Some(Button::R1), "Channel up");
        assert_eq!(remote_button(167), Some(Button::L1), "Channel down");
        assert_eq!(remote_button(172), Some(Button::Mode), "Guide");
        assert_eq!(remote_button(96), None, "a pad's A stays the pad's");
        assert_eq!(remote_button(3), None, "Home is Android TV's");
        assert!(is_remote_ok(23) && is_remote_ok(66) && !is_remote_ok(96));
    }

    #[test]
    fn the_sheet_offers_what_the_bar_names_and_a_remote_lacks() {
        let _tv = for_this_thread(true);
        note_bar(&[("HOME", "Quick settings"), ("X", "Details"), ("START", "Settings"), ("A", "Play"), ("< >", "Move")]);
        let bar = last_bar();
        assert_eq!(bar.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["Quick settings", "Details", "Settings"]);
        let mut s = Sheet::new(bar);
        assert_eq!(s.entries.len(), 3, "HOME is on the bar already");
        let (a, b) = (Button::East, Button::South);
        assert_eq!(s.press(Button::Down, a, b), SheetOut::Stay);
        assert_eq!(s.press(Button::Down, a, b), SheetOut::Stay);
        assert_eq!(s.press(a, a, b), SheetOut::Press(Button::Start), "OK on Settings is START");
        assert_eq!(s.press(Button::Down, a, b), SheetOut::Stay);
        assert_eq!(s.sel, 0, "round from the last to the first");
        assert_eq!(s.press(Button::Up, a, b), SheetOut::Stay);
        assert_eq!(s.sel, 2);
        assert_eq!(s.press(b, a, b), SheetOut::Close);
        assert_eq!(s.press(Button::North, a, b), SheetOut::Press(Button::North), "a pad's X does the X row");
        // A page that names nothing a remote lacks still offers the quick settings; a notice in front offers only them.
        note_bar(&[("A", "OK"), ("B", "Back")]);
        let s = Sheet::new(last_bar());
        assert_eq!(s.entries, [Entry { key: "HOME".into(), label: QUICK_LABEL.into(), button: Button::Mode }]);
        note_no_bar();
        assert!(last_bar().is_empty());
    }

    #[test]
    fn a_pair_of_shoulders_on_the_bar_is_a_row_each_in_the_sheet() {
        // Found in the 0.9 hint-bar check: Play History's "L1 R1 Week, month, year" and a zoomed manual's "L1/R1 Page" gave the
        // sheet nothing, so a five-key remote could never switch the span or turn a page there.
        let _tv = for_this_thread(true);
        note_bar(&[("L1 R1", "Week, month, year"), ("< >", "Earlier, later"), ("L1/R1", "Page"), ("L2/R2", "Letter"), ("A", "Details")]);
        let rows: Vec<(String, Button)> = last_bar().into_iter().map(|e| (e.key, e.button)).collect();
        assert_eq!(rows, [("L1".into(), Button::L1), ("R1".into(), Button::R1), ("L2".into(), Button::L2), ("R2".into(), Button::R2)], "the D-pad's pair is the remote's own");
        assert_eq!(bar_for(&[("L1 R1", "Scroll"), ("B", "Back")], true)[0], HOLD_HINT, "a remote is told where they are");
    }

    #[test]
    fn a_remote_sees_hold_ok_where_the_bar_names_keys_it_lacks() {
        let home = [("HOME", "Quick settings"), ("X", "Details"), ("START", "Settings"), ("A", "Play")];
        assert_eq!(bar_for(&home, true), [HOLD_HINT, ("X", "Details"), ("START", "Settings"), ("A", "Play")]);
        assert_eq!(bar_for(&home, false), home, "a pad presses them itself");
        let page = [("Y", "Star"), ("B", "Back"), ("A", "Play")];
        assert_eq!(bar_for(&page, true), [HOLD_HINT, ("Y", "Star"), ("B", "Back"), ("A", "Play")]);
        let plain = [("B", "Back"), ("A", "OK")];
        assert_eq!(bar_for(&plain, true), plain, "nothing to hold for");
    }

    #[test]
    fn off_tv_nothing_is_kept_and_the_window_is_the_page() {
        let _tv = for_this_thread(false);
        note_bar(&[("X", "Details")]);
        assert!(last_bar().is_empty());
        assert_eq!(safe_size(1920, 1080), (1920, 1080));
        let _on = for_this_thread(true);
        assert_eq!(safe_size(1920, 1080), (1728, 972));
    }
}
