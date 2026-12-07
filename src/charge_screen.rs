//! The charge screen: what pocket-ui shows when the bootloader started the device only because a charger was plugged in
//! while it was off (docs/CHARGE-SCREEN.md).
//!
//! The RG556's bootloader (Unisoc LK) wakes a device that was switched off on the charger in its charge mode and starts
//! our system with `androidboot.mode=charger`. Android shows only a charging picture then; our system used to start in
//! full, into the shelf. Now pocket-ui sees the mark at its start and runs this small screen instead of the App
//! (`app_charge` paints it, as `app_rescue` paints safe mode): the battery and its percentage, nothing read from the
//! library, no game, Wi-Fi off. The screen goes dark after [`LIT_FOR`]; a short press of Power (or any button) shows
//! it again; Power held for [`HOLD_TO_START`] starts pocket-ui as usual; the charger unplugged for [`UNPLUGGED_FOR`]
//! switches the device off again.
//!
//! The mark: the RG556's kernel has its command line built in (`CMDLINE_FORCE`), so `/proc/cmdline` never has it; LK's
//! own arguments stay readable in the device tree's `/chosen/bootargs`, which is read first. `/proc/cmdline` is read
//! too, for a kernel that takes LK's line. Once the player chose to start, [`DONE_MARK`] (in /run, gone at the next
//! boot) keeps every later start of pocket-ui in this boot (a restart, an update) out of the charge screen.
//!
//! Everything here is plain logic with the clock passed in (`Charge`), so the rules are unit-tested; the app does the
//! painting, the screen, the Wi-Fi radio and the power-off.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long the screen stays lit after the start and after a press.
pub const LIT_FOR: Duration = Duration::from_secs(10);
/// How long Power is held to start pocket-ui as usual (Android's charger screen asks the same of its power key).
pub const HOLD_TO_START: Duration = Duration::from_secs(2);
/// How long the charger must be gone before the device switches off: a cable that wobbles in its socket doesn't.
pub const UNPLUGGED_FOR: Duration = Duration::from_secs(3);
/// How often the battery is read while the screen runs (three sysfs files; the unplug is noticed within a second).
pub const POLL: Duration = Duration::from_secs(1);

/// The mark the bootloader leaves on a charger start.
pub const CHARGER_ARG: &str = "androidboot.mode=charger";
/// LK's own arguments (kept in the device tree even when the kernel uses its built-in command line).
pub const DT_BOOTARGS: &str = "/proc/device-tree/chosen/bootargs";
pub const CMDLINE: &str = "/proc/cmdline";
/// Left once the player chose to start from the charge screen: later starts of pocket-ui in this boot go straight on.
pub const DONE_MARK: &str = "/run/pocket-ui-charge-done";
/// There while the charge screen holds the Wi-Fi radio off: the radios it blocked, one rfkill name a line, so a
/// charge screen started again (after a crash) and the way out put back exactly those. A watchdog outside pocket-ui that
/// brings the Wi-Fi back by itself (the RG556 test card's `rg556-wifiwd`) should leave it alone while this file is there.
pub const WIFI_NOTE: &str = "/run/pocket-ui-charge-wifi";
/// There while the charge screen runs: the launcher doesn't make the version `known-good` for such a run
/// (`run-pocket-ui.sh`, `CHARGE_FILE`), it never ran the shelf.
pub const SCREEN_FLAG: &str = "/run/pocket-ui-charge-screen";

/// `POCKETUI_CHARGE_SCREEN`: `1` shows the charge screen whatever the bootloader said (tests, the virtual device),
/// `0` never shows it.
pub const ENV: &str = "POCKETUI_CHARGE_SCREEN";

/// Whether a boot line (`/proc/cmdline`, or the device tree's bootargs with their NUL) names a charger start.
pub fn charger_boot(line: &str) -> bool {
    line.split(|c: char| c.is_whitespace() || c == '\0').any(|w| w == CHARGER_ARG)
}

/// Where the decision is read from; `System::default()` is the device's.
#[derive(Clone, Debug)]
pub struct Sources {
    pub bootargs: PathBuf,
    pub cmdline: PathBuf,
    pub done: PathBuf,
}

impl Default for Sources {
    fn default() -> Self {
        Sources { bootargs: DT_BOOTARGS.into(), cmdline: CMDLINE.into(), done: DONE_MARK.into() }
    }
}

/// Whether this start of pocket-ui is the charge screen: the bootloader started for the charger, and the player hasn't
/// chosen to start yet in this boot. `env` is `POCKETUI_CHARGE_SCREEN`.
pub fn wanted(src: &Sources, env: Option<&str>) -> bool {
    match env.map(str::trim) {
        Some("1") => return true,
        Some("0") => return false,
        _ => {}
    }
    if src.done.exists() {
        return false;
    }
    [&src.bootargs, &src.cmdline].iter().any(|p| std::fs::read(p).is_ok_and(|b| charger_boot(&String::from_utf8_lossy(&b))))
}

/// The device's: `wanted` with the real files and the environment.
pub fn wanted_now() -> bool {
    wanted(&Sources::default(), std::env::var(ENV).ok().as_deref())
}

/// What the screen does next, told by `Charge`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Light the screen (and paint).
    ScreenOn,
    /// Dark screen.
    ScreenOff,
    /// Paint again (the figure changed, or "Starting…" is to show).
    Repaint,
    /// Power held long enough: leave the charge screen, pocket-ui starts as usual.
    Start,
    /// The charger has been gone for `UNPLUGGED_FOR`: switch off.
    PowerOff,
}

/// The battery as the screen shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub percent: u8,
    /// On the charger (charging or full); None when no charger state can be read.
    pub plugged: Option<bool>,
    pub full: bool,
}

/// What the screen says under the figure.
pub fn status_line(r: Option<&Reading>) -> &'static str {
    match r {
        None => "Battery level unknown",
        Some(r) if r.full || r.percent >= 100 => "Charged",
        Some(r) if r.plugged == Some(false) => "Not charging",
        Some(_) => "Charging",
    }
}

/// The figure: "83%", or "–" without a reading.
pub fn percent_label(r: Option<&Reading>) -> String {
    r.map_or_else(|| "\u{2013}".to_string(), |r| format!("{}%", r.percent))
}

/// The charge screen's rules: the lit screen, the power key, the unplug. No clock of its own.
#[derive(Debug)]
pub struct Charge {
    lit_until: Option<Instant>,
    power_down: Option<Instant>,
    /// Since when the charger has been gone (None: plugged, or unknown).
    unplugged_since: Option<Instant>,
    /// Start or power-off was told; nothing more happens.
    pub leaving: Option<Step>,
    pub reading: Option<Reading>,
}

impl Charge {
    /// The screen as it opens: lit.
    pub fn new(now: Instant, reading: Option<Reading>) -> Charge {
        Charge { lit_until: Some(now + LIT_FOR), power_down: None, unplugged_since: None, leaving: None, reading }
    }

    pub fn lit(&self) -> bool {
        self.lit_until.is_some()
    }

    /// Power held now, and for how long.
    pub fn held_for(&self, now: Instant) -> Option<Duration> {
        self.power_down.map(|t| now.saturating_duration_since(t))
    }

    fn light(&mut self, now: Instant) -> Step {
        let was = self.lit();
        self.lit_until = Some(now + LIT_FOR);
        if was { Step::Nothing } else { Step::ScreenOn }
    }

    /// The power key went down.
    pub fn power_pressed(&mut self, now: Instant) -> Step {
        if self.leaving.is_some() {
            return Step::Nothing;
        }
        // Repeats of a held key don't start the hold again.
        if self.power_down.is_none() {
            self.power_down = Some(now);
        }
        Step::Nothing
    }

    /// The device the power key was held on went away: the hold ends without a start or a screen change.
    pub fn power_lost(&mut self) {
        self.power_down = None;
    }

    /// The power key went up: a short press shows the screen, or darkens it when it was lit (as Android's).
    pub fn power_released(&mut self, now: Instant) -> Step {
        let Some(down) = self.power_down.take() else { return Step::Nothing };
        if self.leaving.is_some() {
            return Step::Nothing;
        }
        if now.saturating_duration_since(down) >= HOLD_TO_START {
            return self.start();
        }
        if self.lit() {
            self.lit_until = None;
            Step::ScreenOff
        } else {
            self.light(now)
        }
    }

    /// Any other button: the screen shows (and stays lit a while longer).
    pub fn button(&mut self, now: Instant) -> Step {
        if self.leaving.is_some() {
            return Step::Nothing;
        }
        self.light(now)
    }

    fn start(&mut self) -> Step {
        self.leaving = Some(Step::Start);
        self.lit_until = Some(far());
        Step::Start
    }

    /// A new battery reading.
    pub fn read(&mut self, now: Instant, reading: Option<Reading>) -> Step {
        if self.leaving.is_some() {
            return Step::Nothing;
        }
        let changed = reading != self.reading;
        self.reading = reading;
        match reading.and_then(|r| r.plugged) {
            Some(false) => {
                let since = *self.unplugged_since.get_or_insert(now);
                // Not while Power is held: the player is starting it (the hold decides first).
                if now.saturating_duration_since(since) >= UNPLUGGED_FOR && self.power_down.is_none() {
                    self.leaving = Some(Step::PowerOff);
                    self.lit_until = Some(far());
                    return Step::PowerOff;
                }
            }
            // Plugged again, or nothing to tell: the count starts afresh.
            _ => self.unplugged_since = None,
        }
        if changed && self.lit() { Step::Repaint } else { Step::Nothing }
    }

    /// The clock moved on: Power held long enough starts, a lit screen whose time is up goes dark.
    pub fn tick(&mut self, now: Instant) -> Step {
        if self.leaving.is_some() {
            return Step::Nothing;
        }
        if self.held_for(now).is_some_and(|d| d >= HOLD_TO_START) {
            return self.start();
        }
        match self.lit_until {
            // Not while Power is down: its release decides (a short press darkens, a hold starts).
            Some(t) if now >= t && self.power_down.is_none() => {
                self.lit_until = None;
                Step::ScreenOff
            }
            _ => Step::Nothing,
        }
    }

    /// The power-off didn't happen (the command failed or got no answer): back to the screen, lit, and the unplug is
    /// counted afresh, so a charger still gone tries again after `UNPLUGGED_FOR`.
    pub fn power_off_failed(&mut self, now: Instant) {
        if self.leaving == Some(Step::PowerOff) {
            self.leaving = None;
            self.unplugged_since = None;
            self.lit_until = Some(now + LIT_FOR);
        }
    }

    /// When `tick` has something to do next (the end of the lit time, the hold reaching its length).
    pub fn next_deadline(&self) -> Option<Instant> {
        if self.leaving.is_some() {
            return None;
        }
        let hold = self.power_down.map(|t| t + HOLD_TO_START);
        let lit = self.lit_until.filter(|_| self.power_down.is_none());
        match (lit, hold) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
}

/// A time that never comes: a screen that stays lit while pocket-ui starts or the device switches off.
fn far() -> Instant {
    Instant::now() + Duration::from_secs(86_400 * 365)
}

/// The battery now (`battery::read`): None without a readable capacity.
pub fn read_battery(dir: &Path) -> Option<Reading> {
    let s = crate::battery::read(dir, 0)?;
    // Plugged or not from ONE read of the supplies `battery::read_charge` goes by (`battery::inputs`), not from a
    // second one: a replug between two reads must not hand the unplug timer the older answer.
    let states = crate::battery::inputs(dir).states;
    let plugged = if states.contains(&Some(true)) {
        Some(true)
    } else if states.iter().any(Option::is_none) {
        // A charger's `online` there but unreadable says nothing: no unplug from it (an I/O error read
        // as Discharging and switched off a Pocket on its charger).
        None
    } else if !states.is_empty() {
        Some(false)
    } else {
        // No `online` anywhere: the battery's own status (`charging`/`full` false = on battery), when it has one.
        let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
        (!status.trim().is_empty()).then_some(s.plugged())
    };
    Some(Reading { percent: s.capacity, plugged, full: plugged != Some(false) && s.full && s.capacity >= crate::battery::FULL_FROM })
}

// ---- the Wi-Fi radio --------------------------------------------------------------------------------------------

/// The Wi-Fi radios (`/sys/class/rfkill/rfkillN` of type `wlan`) that are on: (name, path of its `soft`).
pub fn wlan_radios_on(rfkill: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(rfkill)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| std::fs::read_to_string(e.path().join("type")).is_ok_and(|t| t.trim() == "wlan"))
        .filter(|e| std::fs::read_to_string(e.path().join("soft")).is_ok_and(|s| s.trim() == "0"))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path().join("soft")))
        .collect();
    out.sort();
    out
}

/// Blocks the Wi-Fi radios that are on, for the time of the charge screen, and notes which in `note` (the radios a
/// previous charge screen of this boot noted stay noted). Not ROCKNIX's Wi-Fi setting: system.cfg is never written, so
/// the next start has the Wi-Fi as the player left it. Returns the radios blocked now.
pub fn radio_off(rfkill: &Path, note: &Path) -> Vec<String> {
    let mut noted: Vec<String> = std::fs::read_to_string(note).unwrap_or_default().lines().map(str::to_string).filter(|l| !l.is_empty()).collect();
    let mut blocked = Vec::new();
    for (name, soft) in wlan_radios_on(rfkill) {
        if !noted.contains(&name) {
            noted.push(name.clone());
        }
        // The note first, whole on the card (atomic): a crash between the two leaves a radio noted that is still on, never
        // one off and forgotten; no note, no block.
        if crate::fsutil::write_atomic(note, (noted.join("\n") + "\n").as_bytes()).is_err() {
            eprintln!("charge: Wi-Fi note not written, {name} stays on");
            continue;
        }
        if std::fs::write(&soft, "1").is_ok() {
            blocked.push(name);
        }
    }
    blocked
}

/// Puts back the radios `radio_off` blocked (by the note) and removes the note. Returns the ones unblocked.
pub fn radio_back(rfkill: &Path, note: &Path) -> Vec<String> {
    let Ok(noted) = std::fs::read_to_string(note) else { return Vec::new() };
    let mut back = Vec::new();
    let mut left = Vec::new();
    for name in noted.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains('/') && !l.contains("..")) {
        let radio = rfkill.join(name);
        // A radio gone since (its driver reloaded) has nothing to put back.
        if !radio.exists() || std::fs::write(radio.join("soft"), "0").is_ok() {
            back.push(name.to_string());
        } else {
            left.push(name.to_string());
        }
    }
    // One that couldn't be put back stays noted for the next try.
    if left.is_empty() {
        let _ = std::fs::remove_file(note);
    } else {
        let _ = crate::fsutil::write_atomic(note, (left.join("\n") + "\n").as_bytes());
    }
    back
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn only_the_bootloaders_charger_start_is_a_charger_start() {
        // The RG556's LK line as the device tree keeps it (NUL at the end), and the normal one.
        assert!(charger_boot("console=ttyS1 androidboot.mode=charger androidboot.slot_suffix=_b\0"));
        assert!(charger_boot("androidboot.mode=charger"));
        assert!(!charger_boot("console=ttyS1 androidboot.mode=normal androidboot.slot_suffix=_b\0"));
        assert!(!charger_boot("xandroidboot.mode=charger androidboot.mode=chargerx"));
        assert!(!charger_boot(""));
    }

    #[test]
    fn the_device_tree_decides_and_the_done_mark_and_env_override_it() {
        let d = TestDir::new("charge-wanted");
        let src = Sources { bootargs: d.join("bootargs"), cmdline: d.join("cmdline"), done: d.join("done") };
        // Nothing readable (a computer, the virtual device): no charge screen.
        assert!(!wanted(&src, None));
        // The kernel's own line has no mark (CMDLINE_FORCE), LK's has.
        std::fs::write(&src.cmdline, "quiet root=x\n").unwrap();
        std::fs::write(&src.bootargs, b"androidboot.mode=normal\0").unwrap();
        assert!(!wanted(&src, None));
        std::fs::write(&src.bootargs, b"earlycon androidboot.mode=charger androidboot.slot_suffix=_b\0").unwrap();
        assert!(wanted(&src, None));
        assert!(!wanted(&src, Some("0")));
        // A kernel that takes LK's line.
        std::fs::remove_file(&src.bootargs).unwrap();
        std::fs::write(&src.cmdline, "quiet androidboot.mode=charger\n").unwrap();
        assert!(wanted(&src, None));
        // Chosen to start: every later pocket-ui start of this boot goes on.
        std::fs::write(&src.done, "").unwrap();
        assert!(!wanted(&src, None));
        assert!(wanted(&src, Some("1")), "forced for tests");
    }

    #[test]
    fn the_screen_goes_dark_after_its_time_and_a_short_power_press_shows_it_again() {
        let t = t0();
        let mut c = Charge::new(t, None);
        assert!(c.lit());
        assert_eq!(c.tick(t + LIT_FOR - Duration::from_millis(1)), Step::Nothing);
        assert_eq!(c.tick(t + LIT_FOR), Step::ScreenOff);
        assert!(!c.lit());
        let p = t + Duration::from_secs(30);
        assert_eq!(c.power_pressed(p), Step::Nothing);
        assert_eq!(c.power_released(p + Duration::from_millis(150)), Step::ScreenOn);
        assert!(c.lit());
        // A second short press darkens it again.
        let q = p + Duration::from_secs(2);
        c.power_pressed(q);
        assert_eq!(c.power_released(q + Duration::from_millis(120)), Step::ScreenOff);
        // Any other button shows it, and keeps it lit from that press on.
        let r = q + Duration::from_secs(5);
        assert_eq!(c.button(r), Step::ScreenOn);
        assert_eq!(c.button(r + Duration::from_secs(5)), Step::Nothing);
        assert_eq!(c.tick(r + LIT_FOR), Step::Nothing, "lit time counts from the last press");
        assert_eq!(c.tick(r + Duration::from_secs(5) + LIT_FOR), Step::ScreenOff);
    }

    #[test]
    fn power_held_for_two_seconds_starts_while_held_and_only_once() {
        let t = t0();
        let mut c = Charge::new(t, None);
        c.power_pressed(t);
        // Key repeats while held don't restart the hold.
        c.power_pressed(t + Duration::from_millis(500));
        assert_eq!(c.next_deadline(), Some(t + HOLD_TO_START));
        assert_eq!(c.tick(t + HOLD_TO_START - Duration::from_millis(1)), Step::Nothing);
        assert_eq!(c.tick(t + HOLD_TO_START), Step::Start);
        assert!(c.lit(), "\"Starting…\" stays on screen");
        // The release after it, more ticks, an unplug: nothing more.
        assert_eq!(c.power_released(t + Duration::from_secs(3)), Step::Nothing);
        assert_eq!(c.tick(t + Duration::from_secs(60)), Step::Nothing);
        let gone = Some(Reading { percent: 50, plugged: Some(false), full: false });
        assert_eq!(c.read(t + Duration::from_secs(61), gone), Step::Nothing);
        assert_eq!(c.read(t + Duration::from_secs(70), gone), Step::Nothing);
        assert_eq!(c.leaving, Some(Step::Start));
        // A busy loop that saw the release before the tick: the release starts.
        let mut late = Charge::new(t, None);
        late.power_pressed(t);
        assert_eq!(late.power_released(t + HOLD_TO_START + Duration::from_millis(5)), Step::Start);
    }

    #[test]
    fn unplugging_switches_off_after_the_grace_and_a_wobble_does_not() {
        let t = t0();
        let on = Some(Reading { percent: 40, plugged: Some(true), full: false });
        let off = Some(Reading { percent: 40, plugged: Some(false), full: false });
        let mut c = Charge::new(t, on);
        assert_eq!(c.read(t + Duration::from_secs(1), off), Step::Repaint);
        assert_eq!(c.read(t + Duration::from_secs(2), off), Step::Nothing);
        // Back in before the grace: the count starts again.
        assert_eq!(c.read(t + Duration::from_secs(3), on), Step::Repaint);
        assert_eq!(c.read(t + Duration::from_secs(4), off), Step::Repaint);
        assert_eq!(c.read(t + Duration::from_secs(4) + UNPLUGGED_FOR - Duration::from_millis(1), off), Step::Nothing);
        assert_eq!(c.read(t + Duration::from_secs(4) + UNPLUGGED_FOR, off), Step::PowerOff);
        assert_eq!(c.leaving, Some(Step::PowerOff));
        assert!(c.lit(), "\"Switching off…\" shows");
        // Power held afterwards doesn't start.
        c.power_pressed(t + Duration::from_secs(20));
        assert_eq!(c.tick(t + Duration::from_secs(30)), Step::Nothing);
    }

    #[test]
    fn power_held_keeps_the_screen_lit_and_wins_over_an_unplug() {
        let t = t0();
        let off = Some(Reading { percent: 40, plugged: Some(false), full: false });
        let mut c = Charge::new(t, Some(Reading { percent: 40, plugged: Some(true), full: false }));
        // Pressed just before the lit time ends: the screen stays lit while held, and a short press then darkens it.
        let p = t + LIT_FOR - Duration::from_millis(100);
        c.power_pressed(p);
        assert_eq!(c.tick(t + LIT_FOR + Duration::from_millis(50)), Step::Nothing);
        assert!(c.lit());
        assert_eq!(c.next_deadline(), Some(p + HOLD_TO_START), "only the hold is due while Power is down");
        assert_eq!(c.power_released(p + Duration::from_millis(200)), Step::ScreenOff);
        // Unplugged while Power is held: the hold starts, nothing switches off under the finger.
        let q = t + Duration::from_secs(30);
        c.power_pressed(q);
        for ms in (0..1900).step_by(100) {
            assert_ne!(c.read(q + Duration::from_millis(ms) + UNPLUGGED_FOR, off), Step::PowerOff);
        }
        assert_eq!(c.tick(q + HOLD_TO_START), Step::Start);
    }

    #[test]
    fn a_power_off_that_fails_goes_back_to_the_screen_and_tries_again() {
        let t = t0();
        let off = Some(Reading { percent: 40, plugged: Some(false), full: false });
        let mut c = Charge::new(t, off);
        c.read(t, off);
        assert_eq!(c.read(t + UNPLUGGED_FOR, off), Step::PowerOff);
        let f = t + Duration::from_secs(70);
        c.power_off_failed(f);
        assert_eq!(c.leaving, None);
        assert!(c.lit());
        // Buttons work again; Power held still starts.
        assert_eq!(c.button(f), Step::Nothing);
        assert_eq!(c.read(f + Duration::from_secs(1), off), Step::Nothing, "the unplug counts afresh");
        assert_eq!(c.read(f + Duration::from_secs(1) + UNPLUGGED_FOR, off), Step::PowerOff, "and tries again");
    }

    #[test]
    fn a_battery_that_cant_tell_the_charger_never_switches_off() {
        let t = t0();
        let unknown = Some(Reading { percent: 40, plugged: None, full: false });
        let mut c = Charge::new(t, unknown);
        for s in 1..60 {
            assert_ne!(c.read(t + Duration::from_secs(s), unknown), Step::PowerOff);
            assert_ne!(c.read(t + Duration::from_secs(s), None), Step::PowerOff);
        }
    }

    #[test]
    fn every_state_has_words_to_show_even_without_a_battery() {
        assert_eq!(status_line(None), "Battery level unknown");
        assert_eq!(percent_label(None), "\u{2013}");
        let r = |percent, plugged, full| Reading { percent, plugged, full };
        assert_eq!(status_line(Some(&r(42, Some(true), false))), "Charging");
        assert_eq!(status_line(Some(&r(42, None, false))), "Charging");
        assert_eq!(status_line(Some(&r(100, Some(true), true))), "Charged");
        assert_eq!(status_line(Some(&r(42, Some(false), false))), "Not charging");
        assert_eq!(percent_label(Some(&r(7, Some(true), false))), "7%");
    }

    /// The RG556's supplies as stage 1 logs them: `aw32257` (online) and `battery` (status, capacity).
    fn rg556_supplies(d: &TestDir, online: &str, status: &str, capacity: &str) -> PathBuf {
        let ps = d.join("power_supply");
        let aw = ps.join("aw32257");
        let bat = ps.join("battery");
        std::fs::create_dir_all(&aw).unwrap();
        std::fs::create_dir_all(&bat).unwrap();
        std::fs::write(aw.join("type"), "USB\n").unwrap();
        std::fs::write(aw.join("online"), format!("{online}\n")).unwrap();
        std::fs::write(bat.join("type"), "Battery\n").unwrap();
        std::fs::write(bat.join("status"), format!("{status}\n")).unwrap();
        std::fs::write(bat.join("capacity"), format!("{capacity}\n")).unwrap();
        bat
    }

    #[test]
    fn the_rg556_supplies_tell_plugged_and_unplugged() {
        let d = TestDir::new("charge-read");
        let bat = rg556_supplies(&d, "1", "Charging", "81");
        assert_eq!(read_battery(&bat), Some(Reading { percent: 81, plugged: Some(true), full: false }));
        let bat = rg556_supplies(&d, "0", "Discharging", "80");
        assert_eq!(read_battery(&bat), Some(Reading { percent: 80, plugged: Some(false), full: false }));
        let bat = rg556_supplies(&d, "1", "Full", "100");
        assert_eq!(read_battery(&bat), Some(Reading { percent: 100, plugged: Some(true), full: true }));
        // No status and only a gamepad's supply with `online`: the charger can't be told, so nothing switches off.
        let d2 = TestDir::new("charge-read-pad");
        let ps = d2.join("power_supply");
        let (bat2, pad) = (ps.join("battery"), ps.join("hid-00:11:22-battery"));
        std::fs::create_dir_all(&bat2).unwrap();
        std::fs::create_dir_all(&pad).unwrap();
        std::fs::write(bat2.join("capacity"), "50\n").unwrap();
        std::fs::write(pad.join("type"), "Battery\n").unwrap();
        std::fs::write(pad.join("online"), "0\n").unwrap();
        assert_eq!(read_battery(&bat2), Some(Reading { percent: 50, plugged: None, full: false }));
        std::fs::write(bat.join("capacity"), "").unwrap();
        assert_eq!(read_battery(&bat), None);
    }

    /// An `online` that can't be read (an I/O error) was taken for an unplug, and the Pocket switched off
    /// on its charger 3 s later. Unknown now, so nothing switches off.
    #[test]
    fn an_unreadable_charger_is_no_unplug() {
        let d = TestDir::new("charge-read-io");
        let bat = rg556_supplies(&d, "1", "Discharging", "70");
        let online = d.join("power_supply").join("aw32257").join("online");
        std::fs::remove_file(&online).unwrap();
        std::fs::create_dir(&online).unwrap(); // there, but reading it fails
        assert_eq!(read_battery(&bat), Some(Reading { percent: 70, plugged: None, full: false }));
    }

    /// The charge screen reads the same supplies as the rest (`battery::inputs`). The Mini V2's stuck
    /// "Charging" with its charger offline and the USB-C port's contract left over is an unplug; a port that is the only
    /// input and can't be read says nothing; with the charger unreadable the port's contract counts.
    #[test]
    fn the_charge_screen_goes_by_the_charger_and_the_port_only_without_one() {
        let d = TestDir::new("charge-read-port");
        let ps = d.join("power_supply");
        let put = |supply: &str, file: &str, v: &str| {
            std::fs::create_dir_all(ps.join(supply)).unwrap();
            std::fs::write(ps.join(supply).join(file), format!("{v}\n")).unwrap();
        };
        for (f, v) in [("type", "Battery"), ("status", "Charging"), ("capacity", "33")] {
            put("battery", f, v);
        }
        put("pm8150b-charger", "type", "USB");
        put("pm8150b-charger", "online", "0");
        put("tcpm-source-psy-c440000.spmi:pmic@2:typec@1500", "type", "USB");
        put("tcpm-source-psy-c440000.spmi:pmic@2:typec@1500", "online", "1");
        let bat = ps.join("battery");
        assert_eq!(read_battery(&bat).unwrap().plugged, Some(false), "Mini V2 05.12.: charger off, port contract left over");

        std::fs::remove_file(ps.join("pm8150b-charger").join("online")).unwrap();
        std::fs::create_dir(ps.join("pm8150b-charger").join("online")).unwrap(); // there, but reading it fails
        assert_eq!(read_battery(&bat).unwrap().plugged, Some(true), "charger unreadable: the port's contract counts");

        std::fs::remove_dir_all(ps.join("pm8150b-charger")).unwrap();
        let port = ps.join("tcpm-source-psy-c440000.spmi:pmic@2:typec@1500").join("online");
        std::fs::remove_file(&port).unwrap();
        std::fs::create_dir(&port).unwrap();
        assert_eq!(read_battery(&bat).unwrap().plugged, None, "the only input unreadable: nothing switches off");
    }

    /// The device Power was held on went away (its release never comes); the hold ends, no start.
    #[test]
    fn a_power_hold_on_a_device_that_went_away_starts_nothing() {
        let t0 = Instant::now();
        let mut c = Charge::new(t0, Some(Reading { percent: 50, plugged: Some(true), full: false }));
        c.power_pressed(t0);
        c.power_lost();
        assert_ne!(c.next_deadline(), Some(t0 + HOLD_TO_START), "no hold deadline left");
        assert_eq!(c.power_released(t0 + HOLD_TO_START * 2), Step::Nothing, "a late release is no start");
    }

    fn radio(dir: &Path, name: &str, kind: &str, soft: &str) {
        let r = dir.join(name);
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(r.join("type"), format!("{kind}\n")).unwrap();
        std::fs::write(r.join("soft"), format!("{soft}\n")).unwrap();
    }

    fn soft(dir: &Path, name: &str) -> String {
        std::fs::read_to_string(dir.join(name).join("soft")).unwrap().trim().to_string()
    }

    #[test]
    fn wifi_goes_off_for_the_charge_screen_and_exactly_what_was_on_comes_back() {
        let d = TestDir::new("charge-radio");
        let rf = d.join("rfkill");
        let note = d.join("note");
        radio(&rf, "rfkill0", "bluetooth", "0");
        radio(&rf, "rfkill1", "wlan", "0");
        radio(&rf, "rfkill2", "wlan", "1");
        assert_eq!(radio_off(&rf, &note), vec!["rfkill1".to_string()]);
        assert_eq!((soft(&rf, "rfkill0").as_str(), soft(&rf, "rfkill1").as_str(), soft(&rf, "rfkill2").as_str()), ("0", "1", "1"));
        // A second charge screen of this boot (after a crash) finds it off and keeps the note.
        assert!(radio_off(&rf, &note).is_empty());
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "rfkill1\n");
        // The way out: only the radio that was on comes back; the player's own off stays off.
        assert_eq!(radio_back(&rf, &note), vec!["rfkill1".to_string()]);
        assert_eq!((soft(&rf, "rfkill1").as_str(), soft(&rf, "rfkill2").as_str()), ("0", "1"));
        assert!(!note.exists());
        assert!(radio_back(&rf, &note).is_empty(), "nothing noted, nothing touched");
        // Wi-Fi the player had off: nothing to block, nothing noted.
        radio(&rf, "rfkill1", "wlan", "1");
        assert!(radio_off(&rf, &note).is_empty());
        assert!(!note.exists());
    }
}
