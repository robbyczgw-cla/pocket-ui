//! The battery's charge beside the clock, read the way Allium reads it, never on the painting thread:
//!
//! * a kernel battery (`/sys/class/power_supply/<name>/capacity` of type `Battery`) where the handheld has one;
//! * the Mini Flip and the Mini Plus: `/customer/app/axp_test`, which prints the power chip's state as JSON
//!   (`{"battery":87,"voltage":4012,"charging":3}`, charging = 3), with Allium's own 100 ms limit;
//! * the first Mini and the Mini v4: the battery's voltage from the SAR ADC (`/dev/sar`), turned into percent with
//!   Allium's own table, and the charger from GPIO 59 (Allium's boot script exports it).
//!
//! No thread of its own: the shell's loop asks `poll` (it wakes at least once a second anyway); every 30 seconds it
//! reads the battery, the power chip's tool runs as a child that is looked at on the next turns of the loop, never
//! waited for. Painting reads two numbers. Nothing found: no number is shown, the clock stays as it was.
//!
//!   POCKET_MINI_BATTERY=87 | 87c | none   for the host's simulations: 87 %, 87 % charging, no battery

use std::path::Path;
use std::time::{Duration, Instant};

/// How often the battery is looked at.
pub const EVERY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Charge {
    pub percent: u8,
    pub charging: bool,
}

/// The `capacity` of the first kernel battery under `root` (a `/sys/class/power_supply`).
pub fn from_sysfs(root: &Path) -> Option<Charge> {
    let mut dirs: Vec<_> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        let kind = std::fs::read_to_string(d.join("type")).unwrap_or_default();
        if kind.trim() != "Battery" {
            continue;
        }
        let Some(p) = std::fs::read_to_string(d.join("capacity")).ok().and_then(|s| s.trim().parse::<i64>().ok()) else { continue };
        let status = std::fs::read_to_string(d.join("status")).unwrap_or_default();
        return Some(Charge { percent: p.clamp(0, 100) as u8, charging: matches!(status.trim(), "Charging" | "Full") });
    }
    None
}

/// axp_test's answer: `{"battery":87,"voltage":4012,"charging":3}`.
pub fn from_axp_json(out: &[u8]) -> Option<Charge> {
    let v: serde_json::Value = serde_json::from_slice(out).ok()?;
    let p = v.get("battery")?.as_i64()?;
    let charging = v.get("charging").and_then(|c| c.as_i64()) == Some(3);
    Some(Charge { percent: p.clamp(0, 100) as u8, charging })
}

/// Allium's table from the SAR ADC's value to percent (miyoo283.rs).
pub fn sar_percent(value: i32) -> u8 {
    let p = match value {
        578..=i32::MAX => 100,
        528..=577 => value - 478,
        512..=527 => (value as f64 * 2.125 - 1068.0) as i32,
        480..=511 => (value as f64 * 0.51613 - 243.742) as i32,
        _ => 0,
    };
    p.clamp(0, 100) as u8
}

/// The SAR ADC's battery value (the first Mini, the Mini v4), as Allium reads it: `SAR_INIT` once, then
/// `SAR_SET_CHANNEL_READ_VALUE` with a `{channel, value}` the driver fills in.
#[cfg(target_os = "linux")]
fn sar(inited: &mut bool) -> Option<Charge> {
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct AdcConfig {
        channel: i32,
        value: i32,
    }
    // _IO('a', 0) and _IO('a', 1).
    const SAR_INIT: libc::c_ulong = 0x6100;
    const SAR_READ: libc::c_ulong = 0x6101;
    let f = std::fs::File::open("/dev/sar").ok()?;
    // SAFETY: ioctls on our own open file; the read fills in the struct it is given, nothing else.
    unsafe {
        if !*inited {
            if libc::ioctl(f.as_raw_fd(), SAR_INIT as _, std::ptr::null::<u8>()) < 0 {
                return None;
            }
            *inited = true;
        }
        let mut c = AdcConfig { channel: 0, value: 0 };
        if libc::ioctl(f.as_raw_fd(), SAR_READ as _, &mut c as *mut AdcConfig) < 0 {
            return None;
        }
        let charging = std::fs::read_to_string("/sys/class/gpio/gpio59/value").is_ok_and(|v| v.trim() == "1");
        (c.value > 100).then(|| Charge { percent: sar_percent(c.value), charging })
    }
}

#[cfg(not(target_os = "linux"))]
fn sar(_: &mut bool) -> Option<Charge> {
    None
}

/// The host's stand-in: `87`, `87c`, `none`.
fn forced() -> Option<Option<Charge>> {
    let v = std::env::var("POCKET_MINI_BATTERY").ok()?;
    let v = v.trim();
    if v == "none" {
        return Some(None);
    }
    let (n, charging) = match v.strip_suffix('c') {
        Some(n) => (n, true),
        None => (v, false),
    };
    Some(n.parse::<u8>().ok().map(|p| Charge { percent: p.min(100), charging }))
}

/// How this handheld's battery is read (the model as Allium tells them apart, `probe::model`).
#[derive(Clone, Copy)]
enum Source {
    Forced(Option<Charge>),
    Sysfs,
    Axp(&'static str),
    Sar,
    None,
}

fn source() -> Source {
    if let Some(f) = forced() {
        return Source::Forced(f);
    }
    if from_sysfs(Path::new("/sys/class/power_supply")).is_some() {
        return Source::Sysfs;
    }
    if Path::new("/customer/app/axp_test").exists() {
        return Source::Axp("/customer/app/axp_test");
    }
    if Path::new("/dev/sar").exists() {
        return Source::Sar;
    }
    Source::None
}

/// What the shelf paints, and the reading in progress.
pub struct Battery {
    now: Option<Charge>,
    fresh: bool,
    next: Option<Instant>,
    /// Detected battery source, probed once so 30 s polls never re-scan `/sys/class/power_supply`.
    source: Option<Source>,
    /// The power chip's tool running, since when.
    child: Option<(std::process::Child, Instant)>,
    sar_inited: bool,
    said: bool,
    /// Read on the handheld (`polling`); off: what `fixed` or `POCKET_MINI_BATTERY` set, nothing read.
    reads: bool,
    /// Readings finished so far (also the ones that found the same charge): the player's low-battery watch counts
    /// each once (`LowWatch`).
    readings: u32,
}

impl Default for Battery {
    /// Nothing read (the tests, the host's snapshots): what `POCKET_MINI_BATTERY` says, else nothing known.
    fn default() -> Self {
        Battery { now: forced().flatten(), fresh: false, next: None, source: None, child: None, sar_inited: false, said: true, reads: false, readings: 0 }
    }
}

impl Battery {
    /// The handheld's battery, read at the first `poll` and every [`EVERY`] after it.
    pub fn polling() -> Battery {
        Battery { said: false, reads: true, ..Battery::default() }
    }

    fn set(&mut self, c: Option<Charge>) {
        self.readings = self.readings.wrapping_add(1);
        if !self.said {
            crate::log(&format!("battery: {}", c.map_or("not readable, not shown".to_string(), |c| format!("{} %{}", c.percent, if c.charging { " charging" } else { "" }))));
            self.said = true;
        }
        if c != self.now {
            self.now = c;
            self.fresh = true;
        }
    }

    /// Called from the shell's loop: a finished reading taken, a new one started when it is time. Never waits.
    pub fn poll(&mut self) {
        if !self.reads {
            return;
        }
        if let Some((child, since)) = &mut self.child {
            match child.try_wait() {
                Ok(Some(_)) => {
                    let mut out = Vec::new();
                    if let Some(o) = child.stdout.as_mut() {
                        use std::io::Read;
                        let _ = o.take(4096).read_to_end(&mut out);
                    }
                    self.child = None;
                    let c = from_axp_json(&out);
                    self.set(c);
                }
                // Allium gives it 100 ms; the loop looks again within a second, so a tool that hangs goes after two.
                Ok(None) if since.elapsed() < Duration::from_secs(2) => {}
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    self.child = None;
                }
            }
            return;
        }
        let now = Instant::now();
        if self.next.is_some_and(|t| now < t) {
            return;
        }
        let src = *self.source.get_or_insert_with(source);
        self.next = match src {
            Source::Forced(_) | Source::None => None,
            _ => Some(now + EVERY),
        };
        match src {
            Source::Forced(c) => self.set(c),
            Source::Sysfs => {
                let c = from_sysfs(Path::new("/sys/class/power_supply"));
                self.set(c);
            }
            Source::Axp(tool) => {
                use std::process::{Command, Stdio};
                match Command::new(tool).stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null()).spawn() {
                    Ok(c) => self.child = Some((c, now)),
                    Err(_) => self.set(None),
                }
            }
            Source::Sar => {
                let mut inited = self.sar_inited;
                let c = sar(&mut inited);
                self.sar_inited = inited;
                self.set(c);
            }
            Source::None => self.set(None),
        }
    }

    /// Next time a battery poll is due (`None` when battery polling is disabled or the source is fixed/missing).
    pub fn next_due(&self) -> Option<Instant> {
        if !self.reads {
            return None;
        }
        if matches!(self.source, Some(Source::Forced(_) | Source::None)) {
            return None;
        }
        self.next
    }

    /// A reading is under way: the loop looks again soon.
    pub fn reading(&self) -> bool {
        self.child.is_some()
    }

    pub fn now(&self) -> Option<Charge> {
        self.now
    }

    /// How many readings have finished (`LowWatch`: each counted once, also one that found the same charge).
    pub fn readings(&self) -> u32 {
        self.readings
    }

    /// The charge changed since the last call: the corner is painted again.
    pub fn take_fresh(&mut self) -> bool {
        std::mem::take(&mut self.fresh)
    }

    #[cfg(test)]
    pub fn fixed(c: Option<Charge>) -> Battery {
        Battery { now: c, ..Battery::default() }
    }

    /// A reading that finished with `c`, as `poll` takes one (the tests).
    #[cfg(test)]
    pub fn finished(&mut self, c: Option<Charge>) {
        self.set(c);
    }
}

/// The built-in player's low-battery warning, as the big pocket-ui's (`pocket_ui::low_battery::Guard`, its readings
/// every [`EVERY`]): once at [`LOW`]`.warn` % or less on battery, once more at [`LOW`]`.critical` % or less after
/// two readings there, again only after a charge above it. The mini only warns: it never saves, quits or switches
/// off on its own (the Miyoo's gauge reads from the voltage and jumps; the player saves the game on its own steps).
///
/// Each finished reading counts once ([`Battery::readings`]), also one that found the same charge, so the second
/// warning needs two readings at the level, never one reading looked at twice. After sleep it starts over.
pub struct LowWatch {
    guard: pocket_ui::low_battery::Guard,
    seen: u32,
}

/// The Miyoo's cells are small (2000 to 3000 mAh) and its percentage comes from the voltage: the small-cell levels.
pub const LOW: pocket_ui::low_battery::Limits = pocket_ui::low_battery::SMALL_CELL;

/// A warning for the player: the battery at this percentage; `urgent` the second one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LowAlert {
    pub percent: u8,
    pub urgent: bool,
}

impl Default for LowWatch {
    fn default() -> Self {
        LowWatch { guard: pocket_ui::low_battery::Guard::new(LOW), seen: 0 }
    }
}

impl LowWatch {
    /// After sleep (or a new battery source): the warnings start over, the readings so far are not counted.
    pub fn restart(&mut self, battery: &Battery) {
        *self = LowWatch { seen: battery.readings(), ..LowWatch::default() };
    }

    /// Looks at `battery` after a `poll`: a reading that finished since the last look goes to the guard.
    pub fn look(&mut self, battery: &Battery) -> Option<LowAlert> {
        let n = battery.readings();
        if n == self.seen {
            return None;
        }
        self.seen = n;
        let level = battery.now().map(|c| pocket_ui::low_battery::Level { percent: c.percent, external_power: c.charging });
        match self.guard.observe(level)? {
            pocket_ui::low_battery::Alert::Low(p) => Some(LowAlert { percent: p, urgent: false }),
            pocket_ui::low_battery::Alert::Critical(p) => Some(LowAlert { percent: p, urgent: true }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axp_tools_answer_is_read_and_3_means_charging() {
        assert_eq!(from_axp_json(br#"{"battery":87,"voltage":4012,"charging":0}"#), Some(Charge { percent: 87, charging: false }));
        assert_eq!(from_axp_json(br#"{"battery":100,"voltage":4200,"charging":3}"#), Some(Charge { percent: 100, charging: true }));
        assert_eq!(from_axp_json(br#"{"battery":140}"#).map(|c| c.percent), Some(100), "clamped");
        assert_eq!(from_axp_json(b"axp: i2c error"), None);
        assert_eq!(from_axp_json(br#"{"voltage":4000}"#), None);
    }

    #[test]
    fn the_sar_value_turns_into_alliums_percent() {
        assert_eq!(sar_percent(600), 100);
        assert_eq!(sar_percent(578), 100);
        assert_eq!(sar_percent(553), 75);
        assert_eq!(sar_percent(528), 50);
        assert_eq!(sar_percent(520), 37);
        assert_eq!(sar_percent(495), 11);
        assert_eq!(sar_percent(470), 0);
    }

    #[test]
    fn a_kernel_battery_is_found_by_its_type_and_other_supplies_are_passed_over() {
        let d = std::env::temp_dir().join(format!("mini-battery-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("ac")).unwrap();
        std::fs::write(d.join("ac/type"), "Mains\n").unwrap();
        std::fs::write(d.join("ac/capacity"), "100\n").unwrap();
        assert_eq!(from_sysfs(&d), None, "a charger is no battery");
        std::fs::create_dir_all(d.join("battery")).unwrap();
        std::fs::write(d.join("battery/type"), "Battery\n").unwrap();
        std::fs::write(d.join("battery/capacity"), "42\n").unwrap();
        std::fs::write(d.join("battery/status"), "Discharging\n").unwrap();
        assert_eq!(from_sysfs(&d), Some(Charge { percent: 42, charging: false }));
        std::fs::write(d.join("battery/status"), "Charging\n").unwrap();
        assert_eq!(from_sysfs(&d), Some(Charge { percent: 42, charging: true }));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_change_is_fresh_once_and_nothing_known_is_none() {
        let mut b = Battery::fixed(None);
        assert_eq!(b.now(), None);
        b.set(Some(Charge { percent: 55, charging: false }));
        assert!(b.take_fresh());
        assert!(!b.take_fresh());
        b.set(Some(Charge { percent: 55, charging: false }));
        assert!(!b.take_fresh(), "the same charge paints nothing again");
        assert_eq!(b.now(), Some(Charge { percent: 55, charging: false }));
    }

    /// The power chip's tool runs as a child the loop never waits for: started at one turn, read at a later one.
    #[test]
    fn the_tool_is_never_waited_for_and_its_answer_comes_at_a_later_turn() {
        let d = std::env::temp_dir().join(format!("mini-battery-axp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let tool = d.join("axp_test");
        std::fs::write(&tool, "#!/bin/sh\nsleep 0.3\necho '{\"battery\":64,\"voltage\":3900,\"charging\":3}'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        let tool: &'static str = Box::leak(tool.display().to_string().into_boxed_str());
        let mut b = Battery { reads: true, said: true, ..Battery::default() };
        b.now = None;
        let t0 = Instant::now();
        // As `poll` starts it.
        b.child = Some((std::process::Command::new(tool).stdout(std::process::Stdio::piped()).spawn().unwrap(), t0));
        b.next = Some(t0 + EVERY);
        b.poll();
        assert!(t0.elapsed() < Duration::from_millis(200), "the loop is not held up");
        assert!(b.reading() && b.now().is_none());
        while b.reading() && t0.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
            b.poll();
        }
        assert_eq!(b.now(), Some(Charge { percent: 64, charging: true }));
        assert!(b.take_fresh());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The player's warning comes once at 10 % on battery and once more at 5 % after two readings there, each finished
    /// reading counted once (a reading looked at twice is one, two readings of the same charge are two), never on the
    /// charger, again after a charge, and from the start after sleep. Nothing else: no switching off.
    #[test]
    fn the_low_battery_watch_warns_at_10_and_5_percent_and_counts_each_reading_once() {
        let on = |p| Some(Charge { percent: p, charging: false });
        let mut b = Battery::default();
        let mut w = LowWatch::default();
        let step = |b: &mut Battery, w: &mut LowWatch, c| {
            b.finished(c);
            w.look(b)
        };
        assert_eq!(step(&mut b, &mut w, on(40)), None);
        assert_eq!(step(&mut b, &mut w, on(11)), None);
        assert_eq!(step(&mut b, &mut w, on(10)), Some(LowAlert { percent: 10, urgent: false }));
        assert_eq!(step(&mut b, &mut w, on(9)), None, "once");
        assert_eq!(step(&mut b, &mut w, on(5)), None, "one reading at 5 % is not enough");
        assert_eq!(w.look(&b), None, "the same reading looked at again does not count twice");
        assert_eq!(step(&mut b, &mut w, on(5)), Some(LowAlert { percent: 5, urgent: true }), "a second reading of the same charge counts");
        assert_eq!(step(&mut b, &mut w, on(4)), None, "the second warning once too");
        assert_eq!(step(&mut b, &mut w, None), None, "an unreadable battery is never low");
        assert_eq!(step(&mut b, &mut w, Some(Charge { percent: 4, charging: true })), None, "on the charger: nothing");
        assert_eq!(step(&mut b, &mut w, on(9)), Some(LowAlert { percent: 9, urgent: false }), "after the charger the first warning again");
        // Sleep: the watch starts over, the reading before it is not counted again.
        w.restart(&b);
        assert_eq!(w.look(&b), None);
        assert_eq!(step(&mut b, &mut w, on(8)), Some(LowAlert { percent: 8, urgent: false }), "after sleep the warning comes again");
    }
}
