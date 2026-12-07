//! Battery page and the battery's sysfs reading: one `Sample` of capacity, charging state, voltage and
//! current; how it is shown (headline, graph, details); and the hooks the rest of the app uses.
//!
//! The history behind the page (48 hours, one sample a minute, kept over restarts) is
//! `battery_history`; what it means in time (time left, full in, the draw of a system) is
//! `battery_estimate`. The sign of `current_now` differs between fuel gauges (the Mini V2's reads
//! positive on battery and negative while charging). The charging state comes from `status` and
//! the system power supplies, never from the sign.
//!
//! What the Mini V2 exposes in `/sys/class/power_supply/battery` (checked on the device, 22 Oct 2026):
//! `capacity` (whole percent), `status`, `voltage_now` (µV), `current_now` (µA), `temp` (0.1 °C),
//! `charge_full_design` (3 850 000 µAh) and the design voltage limits. There is no `charge_now`,
//! `energy_now` or `power_now`. The RG556's (checked 30.11.2026) has `current_now` (negative on battery,
//! −322 mA idle), `current_avg`, `charge_now` and `charge_full_design` (5 000 000 µAh). Where `current_now` and the
//! battery's size are both there, the time left is the charge left (the percentage of [`full_mah`]) at the draw of the
//! last minutes, averaged over the minute samples (`battery_estimate::draw_now`); elsewhere the slope of `capacity`.

use std::path::{Path, PathBuf};

use crate::battery_estimate::{Basis, Draw, Estimate};
use crate::gfx::Canvas;
use crate::system_ctl::{Charge, parse_charge};
use crate::text::{Face, Text};

pub use crate::battery_history::{GAP, KEEP};

/// Below this a status of "Full" is not a full battery but charging that stopped early: the Mini V2's kernel reported
/// "Full" at 58 % on the charger (device check, 2026-10-26; pocket-ui sets no charge limit, see docs/STATUS.md).
/// Shown as plugged in, not charging.
pub const FULL_FROM: u8 = 95;

/// The battery's directory in sysfs; `POCKETUI_BATTERY` points somewhere else (tests, the virtual device).
pub fn dir() -> PathBuf {
    PathBuf::from(std::env::var("POCKETUI_BATTERY").unwrap_or_else(|_| "/sys/class/power_supply/battery".into()))
}

/// A power supply belonging to an attached device, such as a gamepad.
pub(crate) fn peripheral_supply(dir: &Path) -> bool {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with("ps-controller")
        || name.starts_with("hid-")
        || std::fs::read_to_string(dir.join("scope")).is_ok_and(|scope| scope.trim() == "Device")
}

/// The USB-C port's own supply from the kernel's Type-C state machine (`tcpm-source-psy-<port>`). Its `online` says the
/// port holds a power contract with a partner, not that power reaches the battery: on the Mini V2 (05.12.2026) it read
/// 1 with a 5 V/3 A contract while the charger (`pm8150b-charger`) read `online` 0 and the level fell from 41 to 33 %.
pub(crate) fn port_supply(dir: &Path) -> bool {
    dir.file_name().unwrap_or_default().to_string_lossy().starts_with("tcpm-source-psy")
}

/// Set while the battery's status and the supplies disagree, so the log names a conflict once, not every read.
static CONFLICT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The input supplies the charge state goes by, beside the battery `dir`: no battery, no gamepad's, only ones with an
/// `online` file.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Inputs {
    /// Each one's `online`: Some(on) when readable, None when there but unreadable (an I/O error says nothing).
    pub states: Vec<Option<bool>>,
    /// A USB-C port read online but left out, because a charger answered.
    pub port_overruled: bool,
}

/// The chargers (the chip that takes the power in: `pm8150b-charger`, `aw32257`, `axp20x-usb`, …). A USB-C port
/// ([`port_supply`]) joins them only when no charger can be read: its contract is no proof that power comes in.
pub(crate) fn inputs(dir: &Path) -> Inputs {
    let (mut chargers, mut ports) = (Vec::new(), Vec::new());
    let supplies = dir.parent().and_then(|parent| std::fs::read_dir(parent).ok());
    for entry in supplies.into_iter().flatten().flatten() {
        let supply = entry.path();
        if supply == dir
            || !std::fs::read_to_string(supply.join("type")).is_ok_and(|kind| kind.trim() != "Battery")
            || peripheral_supply(&supply)
        {
            continue;
        }
        let online = match std::fs::read_to_string(supply.join("online")) {
            // ROCKNIX 20261001's SMB5 exports the raw USB plug-in bit (BIT(4)).
            Ok(value) => Some(value.trim() == "1" || (value.trim() == "16" && entry.file_name() == "pm8150b-charger")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => None,
        };
        (if port_supply(&supply) { &mut ports } else { &mut chargers }).push(online);
    }
    if chargers.iter().any(Option::is_some) {
        Inputs { states: chargers, port_overruled: ports.contains(&Some(true)) }
    } else {
        chargers.extend(ports);
        Inputs { states: chargers, port_overruled: false }
    }
}

/// The device battery's state, checked against the system's input supplies ([`inputs`]).
///
/// One online is plugged in (charging or not by the battery's `status`); all of them off (or unreadable) is the
/// battery, whatever `status` says. The battery's `status` can stick: ROCKNIX's SM8250 fuel gauge (`qcom_fg`) hands
/// back the charger status it cached at the charger's last change and kept "Charging" after the unplug (25.11. and
/// 05.12.2026). A device with no `online` anywhere goes by `status`.
pub(crate) fn read_charge(dir: &Path) -> Charge {
    let status = std::fs::read_to_string(dir.join("status")).unwrap_or_default();
    let charge = parse_charge(&status);
    let inputs = inputs(dir);
    if inputs.states.contains(&Some(true)) {
        note_conflict(false, &status, false);
        if charge == Charge::Charging { Charge::Charging } else { Charge::Full }
    } else if !inputs.states.is_empty() {
        note_conflict(inputs.port_overruled || charge == Charge::Charging, &status, inputs.port_overruled);
        Charge::Discharging
    } else {
        note_conflict(false, &status, false);
        charge
    }
}

/// One log line when the battery says "Charging" (or a port holds a contract) while no charger reads online, and one
/// when that ends (any other reading): the first sign of a stuck kernel status in a bug report.
fn note_conflict(now: bool, status: &str, port_online: bool) {
    use std::sync::atomic::Ordering;
    if CONFLICT.swap(now, Ordering::Relaxed) != now {
        if now {
            let port = if port_online { ", Type-C port online" } else { "" };
            eprintln!("battery: status \"{}\"{port} but no charger reads online; showing the battery as in use", status.trim());
        } else {
            eprintln!("battery: status and chargers agree again");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    /// Unix seconds.
    pub t: u64,
    pub capacity: u8,
    pub charging: bool,
    pub full: bool,
    pub mv: u16,
    /// As the fuel gauge reports it (sign depends on the driver).
    pub ma: i32,
    /// Tenths of a degree Celsius.
    pub temp: Option<i16>,
    /// What was running when the sample was taken: 0 = nothing (the menus), n = the n-th name of the
    /// history's tag table (`battery_history::History::tag`), a system id such as "ps2".
    pub tag: u8,
}

/// Bytes of one stored sample.
pub const RECORD: usize = 16;

impl Sample {
    /// `u32 unix seconds | u8 capacity % | u8 flags (1 = charging, 2 = full) | u16 mV | i32 mA |
    /// i16 temperature in 0.1 °C (i16::MIN = unknown) | u8 tag | u8 reserved`, little endian. The first
    /// version of the battery ring had the same layout with the tag byte reserved, so its records read as they are.
    pub fn encode(&self) -> [u8; RECORD] {
        let mut r = [0u8; RECORD];
        r[0..4].copy_from_slice(&(self.t as u32).to_le_bytes());
        r[4] = self.capacity;
        r[5] = self.charging as u8 | (self.full as u8) << 1;
        r[6..8].copy_from_slice(&self.mv.to_le_bytes());
        r[8..12].copy_from_slice(&self.ma.to_le_bytes());
        r[12..14].copy_from_slice(&self.temp.unwrap_or(i16::MIN).to_le_bytes());
        r[14] = self.tag;
        r
    }

    pub fn decode(r: &[u8]) -> Option<Sample> {
        if r.len() < RECORD {
            return None;
        }
        let t = u32::from_le_bytes(r[0..4].try_into().ok()?) as u64;
        let temp = i16::from_le_bytes(r[12..14].try_into().ok()?);
        (t != 0 && r[4] <= 100).then(|| Sample {
            t,
            capacity: r[4],
            charging: r[5] & 1 != 0,
            full: r[5] & 2 != 0,
            mv: u16::from_le_bytes([r[6], r[7]]),
            ma: i32::from_le_bytes(r[8..12].try_into().unwrap()),
            temp: (temp != i16::MIN).then_some(temp),
            tag: r[14],
        })
    }

    /// Plugged in: charging, or full on the charger.
    pub fn plugged(&self) -> bool {
        self.charging || self.full
    }

    /// On the charger and not charging, well below full: the kernel's "Full" or "Not charging" under [`FULL_FROM`].
    pub fn held(&self) -> bool {
        self.full && self.capacity < FULL_FROM
    }

    /// The draw at the moment of the sample in milliwatts, 0 when the gauge reports no current or voltage.
    pub fn mw(&self) -> u32 {
        (self.mv as u64 * self.ma.unsigned_abs() as u64 / 1000) as u32
    }
}

/// The battery's size in mAh: `charge_full` (what the gauge has learned) or else `charge_full_design`, when it is a
/// plausible one (`battery_estimate::FULL_MAH`). A file read: the sampler reads it once (`battery_history::full_mah`).
pub fn full_mah(dir: &Path) -> Option<u32> {
    ["charge_full", "charge_full_design"].iter().find_map(|name| {
        let uah = std::fs::read_to_string(dir.join(name)).ok()?.trim().parse::<i64>().ok()?;
        u32::try_from(uah / 1000).ok().filter(|m| crate::battery_estimate::FULL_MAH.contains(m))
    })
}

/// Reads the battery now; None without a battery (the virtual device without its mock).
pub fn read(dir: &Path, t: u64) -> Option<Sample> {
    let get = |name: &str| std::fs::read_to_string(dir.join(name)).ok().map(|s| s.trim().to_string());
    let num = |name: &str| get(name).and_then(|s| s.parse::<i64>().ok());
    let capacity = num("capacity")?.clamp(0, 100) as u8;
    let charge = read_charge(dir);
    Some(Sample {
        t,
        capacity,
        charging: charge == Charge::Charging,
        full: charge == Charge::Full,
        mv: num("voltage_now").map_or(0, |uv| (uv / 1000).clamp(0, u16::MAX as i64) as u16),
        ma: num("current_now").map_or(0, |ua| (ua / 1000).clamp(i32::MIN as i64, i32::MAX as i64) as i32),
        temp: num("temp").map(|t| t.clamp(i16::MIN as i64 + 1, i16::MAX as i64) as i16),
        tag: 0,
    })
}

/// One sample after a wake, on its own thread (`battery_history::sample_soon`): the caller doesn't wait for it.
pub fn sample_soon(data_dir: &Path) {
    crate::battery_history::sample_soon(data_dir);
}

/// Samples the battery every minute for as long as pocket-ui runs, game or not.
pub fn spawn_sampler(data_dir: PathBuf) {
    crate::battery_history::start(data_dir);
}

/// "about 3 h 20 min", rounded to 10 minutes (5 under an hour): the estimate is not more exact than that.
/// A day or more is only "more than a day".
pub fn about(secs: u64) -> String {
    let m = secs / 60;
    if m >= 24 * 60 {
        "more than a day".to_string()
    } else if m < 60 {
        format!("about {} min", (m / 5 * 5).max(5))
    } else {
        let m = (m + 5) / 10 * 10;
        match m % 60 {
            0 => format!("about {} h", m / 60),
            r => format!("about {} h {r:02} min", m / 60),
        }
    }
}

/// "About 3 h 20 min left", "More than a day left".
fn left_phrase(secs: u64) -> String {
    let a = about(secs);
    let mut chars = a.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    format!("{first}{} left", chars.as_str())
}

/// The headline alone, for a battery that is there: "About 3 h 20 min left", "Full in about 40 min", "Charging",
/// "Full", "Plugged in", "Not enough data yet". Only the Battery page shows a time: everywhere else (the power menu,
/// the status corner) shows the percentage alone (an estimate in passing misleads more than it helps).
pub fn headline(est: Option<&Estimate>) -> String {
    match est {
        Some(Estimate::Left { secs, .. }) => left_phrase(*secs),
        Some(Estimate::Charging { full_in: Some(f), .. }) => format!("Full in {}", about(*f)),
        Some(Estimate::Charging { full_in: None, .. }) => "Charging".into(),
        Some(Estimate::Full) => "Full".into(),
        Some(Estimate::PluggedIn) => "Plugged in".into(),
        Some(Estimate::NotEnough { .. } | Estimate::Changed) | None => "Not enough data yet".into(),
    }
}

/// The headline and the line under it, for the page and for anyone else who wants the estimate.
pub fn describe(now: Option<&Sample>, est: Option<&Estimate>) -> (String, String) {
    let Some(s) = now else {
        return ("No battery found".into(), "This device doesn't report a battery.".into());
    };
    match est {
        Some(Estimate::Left { per_hour, secs, over, basis }) => (
            left_phrase(*secs),
            // From the curve the time doesn't follow the points an hour: the gauge's points are unequal (`battery_curve`).
            if let Basis::Draw { ma } = basis {
                format!("At the current draw of {ma} mA, averaged over the last {} min.", (over / 60).max(1))
            } else if *basis == Basis::Curve {
                format!("Based on how this battery drains, measured over the last {} min.", over / 60)
            } else if *per_hour < 1.0 {
                format!("At the current rate: under 1% an hour, measured over the last {} min.", over / 60)
            } else {
                format!("At the current rate: {per_hour:.0}% an hour, measured over the last {} min.", over / 60)
            },
        ),
        Some(Estimate::Charging { full_in: Some(f), per_hour }) => (
            format!("Full in {}", about(*f)),
            format!("On the charger, about {per_hour:.0}% an hour at the moment."),
        ),
        Some(Estimate::Charging { full_in: None, .. }) => ("Charging".into(), "Time until full needs a few more minutes on the charger.".into()),
        Some(Estimate::Full) => ("Full".into(), "On the charger.".into()),
        Some(Estimate::PluggedIn) => ("Plugged in".into(), "On the charger, not charging at the moment.".into()),
        Some(Estimate::Changed) => ("Not enough data yet".into(), "The draw just changed. The time left follows once it is steady.".into()),
        Some(Estimate::NotEnough { have }) => (
            "Not enough data yet".into(),
            if s.plugged() {
                "An estimate needs time on battery.".into()
            } else {
                format!(
                    "An estimate needs {} min on battery without sleep; {} min so far.",
                    crate::battery_estimate::MIN_SPAN / 60,
                    have / 60
                )
            },
        ),
        None => ("Not enough data yet".into(), "Samples are taken once a minute.".into()),
    }
}

/// "PS2 uses about 9 % an hour, 1.6 W · about 5 h 30 min left at that rate"; `name` is what the person calls
/// the system, `capacity` the charge now (without it, no time left).
pub fn draw_line(name: &str, d: &Draw, capacity: Option<u8>) -> String {
    let verb = if d.tag.is_none() { "use" } else { "uses" };
    let watts = d.watts.map_or(String::new(), |w| format!(", {w:.1} W"));
    let left = capacity.filter(|_| d.per_hour >= 1.0).map_or(String::new(), |c| {
        format!("  ·  {} left at that rate", about((c as f32 / d.per_hour * 3600.0) as u64))
    });
    format!("{name} {verb} about {:.0}% an hour{watts}{left}", d.per_hour)
}

/// "7 h 40 min", "45 min": a sleep's length, to the minute (it is measured, not estimated).
pub fn span(secs: u64) -> String {
    let m = secs / 60;
    match (m / 60, m % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// The Battery page's line for the last sleep (`battery_estimate::last_sleep`): "Last sleep: 3% in 7 h 40 min". The gauge
/// counts whole points, so a sleep that cost none says "under 1%". Short enough for Large German on the Brick's 1024x768.
pub fn sleep_line(s: &crate::battery_estimate::Slept) -> String {
    let long = span(s.secs());
    if s.drop == 0 {
        return format!("Last sleep: under 1% in {long}");
    }
    format!("Last sleep: {}% in {long}", s.drop)
}

/// Hours the graph can show; L1/R1 step through them.
pub const RANGES: [u64; 5] = [3, 6, 12, 24, 48];
/// The range the page opens with when there is a day of history: the last 24 hours.
pub const DEFAULT_RANGE: usize = 3;

/// The range to open with for a history that spans `span` seconds: the smallest that shows all of it, at most a day
/// (twelve minutes of samples are a sliver on 24 hours, and the first hours of a new install look empty).
pub fn range_for(span: u64) -> usize {
    RANGES.iter().position(|h| h * 3600 >= span).unwrap_or(RANGES.len() - 1).min(DEFAULT_RANGE)
}

const LINE: u32 = 0xe9e6de;
const CHARGE: u32 = 0x6fbf8a;
const GRID: u32 = 0x2c2c30;
const LABEL: u32 = 0x8a877f;

/// The capacity graph of the last `hours` into the box (x, y, w, h): a line with a soft fill under it,
/// green where the device was charging, and nothing across a gap (asleep or switched off): the line
/// stops, a faint band marks the time with no samples.
pub fn paint_graph(c: &mut Canvas, text: &mut Text, samples: &[Sample], now: u64, hours: u64, (x, y, w, h): (i32, i32, i32, i32)) {
    // Dark: the constants above; light: ink on paper.
    let p = crate::palette::pal();
    let (line, charge, grid, label_c, hatch) = (p.pick(LINE, 0x2b2925), p.pick(CHARGE, 0x2f7a4b), p.pick(GRID, 0xd6d0c4), p.pick(LABEL, 0x625e56), p.pick(0xffffff, 0x000000));
    let span = hours * 3600;
    let t0 = now.saturating_sub(span);
    let px = |t: u64| x + ((t.saturating_sub(t0)) as f64 / span as f64 * w as f64) as i32;
    let py = |cap: f32| y + h - (h as f32 * cap / 100.0) as i32;
    let visible: Vec<&Sample> = samples.iter().filter(|s| s.t >= t0).collect();
    // Time without samples inside the span (after the first one): a hatch of faint lines, so a gap doesn't
    // look like a fault and can't be taken for the soft fill under the line.
    let band = |c: &mut Canvas, from: u64, to: u64| {
        let (xa, xb) = (px(from.max(t0)), px(to.min(now)).min(x + w));
        for gx in xa.max(x)..xb {
            if (gx - x) % 12 == 0 {
                // A 1 px line: natively a whole screen column (the hairline rule), not every other pixel.
                c.shade_rect(gx, y, 1, h, hatch, 20);
            }
        }
    };
    for pair in visible.windows(2) {
        if pair[1].t - pair[0].t > GAP {
            band(c, pair[0].t, pair[1].t);
        }
    }
    if let Some(last) = visible.last().filter(|l| now.saturating_sub(l.t) > GAP) {
        band(c, last.t, now);
    }
    // Grid: 0, 50 and 100 %, and a tick per hour (every 3 h on the long ranges, every 6 h on two days).
    for (pct, label) in [(100, "100%"), (50, "50%"), (0, "0%")] {
        let gy = y + h - h * pct / 100;
        c.rect(x, gy, w, 2, grid);
        text.draw_right(c, Face::Body, 24, x - 14, gy + 9, label_c, label);
    }
    let step = match hours {
        0..=6 => 1,
        7..=24 => 3,
        _ => 6,
    };
    let ticks: Vec<(i32, String)> = (0..=hours)
        .step_by(step as usize)
        .map(|k| (x + w - (w as u64 * k / hours) as i32, if k == 0 { "now".to_string() } else { format!("-{k} h") }))
        .collect();
    let spots: Vec<(i32, i32)> = ticks.iter().map(|(gx, label)| (*gx, text.width(Face::Body, 24, label))).collect();
    for ((gx, label), at) in ticks.iter().zip(axis_label_xs(&spots, x, w)) {
        c.rect(*gx, y, 2, h, grid);
        if let Some(lx) = at {
            text.draw(c, Face::Body, 24, lx, y + h + 36, label_c, label);
        }
    }
    // On the long ranges several samples share a column; each column is drawn once, or the fill adds up.
    // Each column: (x, the line's y, its colour); painted below as one shape per colour.
    let mut cols: Vec<(i32, i32, u32)> = Vec::new();
    let mut done = i32::MIN;
    for pair in visible.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b.t - a.t > GAP {
            continue;
        }
        let color = if b.plugged() { charge } else { line };
        let (xa, xb) = (px(a.t), px(b.t).max(px(a.t) + 1));
        for gx in xa.max(done + 1)..xb {
            done = gx;
            let f = (gx - xa) as f32 / (xb - xa) as f32;
            let gy = py(a.capacity as f32 + f * (b.capacity as f32 - a.capacity as f32));
            cols.push((gx, gy, color));
        }
    }
    // Soft fill down to the axis, then the line itself, 4 px thick: each a shape of columns, so painted natively the
    // 1 px columns are averaged per screen pixel as before instead of each taking a whole one.
    for color in [line, charge] {
        let mine = || cols.iter().filter(move |k| k.2 == color);
        let Some(left) = mine().map(|k| k.0).min() else { continue };
        let right = mine().map(|k| k.0 + 1).max().unwrap_or(left);
        let top = mine().map(|k| k.1).min().unwrap_or(y).min(y + h);
        c.blend_with((left, top, right - left, y + h - top), color, |put| {
            for &(gx, gy, _) in mine() {
                for fy in gy..y + h {
                    put(gx, fy, 28);
                }
            }
        });
        let strokes: Vec<_> = mine().map(|&(gx, gy, _)| (gx, gy - 2, 1, 4)).collect();
        c.fill_rects(&strokes, color);
    }
    // The newest sample is a dot, if it is recent.
    if let Some(s) = visible.last().filter(|l| now.saturating_sub(l.t) <= GAP) {
        c.disc(px(s.t).min(x + w - 1), py(s.capacity as f32), 6, if s.plugged() { charge } else { line });
    }
}

/// "3.98 V · 1050 mA · 1.6 W · 31 °C" from the newest sample, leaving out what the device doesn't report.
pub fn details(s: &Sample) -> String {
    let mut parts = Vec::new();
    if s.mv > 0 {
        parts.push(format!("{:.2} V", s.mv as f32 / 1000.0));
    }
    if s.ma != 0 {
        parts.push(format!("{} mA", s.ma.unsigned_abs()));
        if s.mv > 0 {
            parts.push(format!("{:.1} W", s.mw() as f32 / 1000.0));
        }
    }
    if let Some(t) = s.temp {
        parts.push(format!("{:.0} °C", t as f32 / 10.0));
    }
    parts.join("  ·  ")
}

/// Where the time axis' labels go: each `(tick x, label width)` centred under its tick inside the chart (a little past
/// its left edge), from "now" at the right to the left; `None` for a label that would touch the one to its right. Korean
/// at Large text on the Brick (22.11.2026) painted "-21시간" into "-24시간": the labels had no room of their own.
fn axis_label_xs(spots: &[(i32, i32)], x: i32, w: i32) -> Vec<Option<i32>> {
    const GAP: i32 = 4;
    let mut left_of_last = i32::MAX;
    spots
        .iter()
        .map(|&(gx, lw)| {
            let lx = (gx - lw / 2).clamp(x - 20, x + w - lw);
            (lx + lw + GAP <= left_of_last).then(|| {
                left_of_last = lx;
                lx
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_time_axis_labels_never_touch_and_keep_what_fits() {
        // English on a wide chart: every label stays where it was (centred under its tick, clamped inside).
        let spots: Vec<(i32, i32)> = (0..=8).map(|k| (1000 - k * 100, 50)).collect();
        let xs = super::axis_label_xs(&spots, 200, 800);
        assert!(xs.iter().all(Option::is_some), "{xs:?}");
        assert_eq!(xs[0], Some(950), "now at the right edge");
        assert_eq!(xs[1], Some(875));
        // Labels wider than the ticks' distance (Korean "-21시간" at Large): every other one goes, none touch.
        let wide: Vec<(i32, i32)> = (0..=8).map(|k| (1000 - k * 100, 120)).collect();
        let xs = super::axis_label_xs(&wide, 200, 800);
        assert!(xs.iter().any(Option::is_none) && xs[0].is_some(), "{xs:?}");
        let kept: Vec<(i32, i32)> = xs.iter().zip(&wide).filter_map(|(lx, (_, lw))| lx.map(|lx| (lx, *lw))).collect();
        for pair in kept.windows(2) {
            assert!(pair[1].0 + pair[1].1 < pair[0].0, "{kept:?}");
        }
        assert!(kept.len() >= 4, "{kept:?}");
    }

    use super::*;
    use crate::testutil::TestDir;

    fn s(t: u64, capacity: u8, charging: bool) -> Sample {
        Sample {
            t,
            capacity,
            charging,
            full: false,
            mv: 3900,
            ma: 500,
            temp: Some(310),
            tag: 0,
        }
    }

    #[test]
    fn records_round_trip() {
        let a = Sample {
            t: 1_790_000_000,
            capacity: 61,
            charging: true,
            full: false,
            mv: 4051,
            ma: -1088,
            temp: None,
            tag: 3,
        };
        assert_eq!(Sample::decode(&a.encode()), Some(a));
        assert_eq!(Sample::decode(&[0u8; RECORD]), None);
        assert_eq!(Sample::decode(&[1u8; 5]), None, "a short record is no record");
    }

    #[test]
    fn reads_sysfs() {
        let dir = TestDir::new("bat-sysfs");
        for (f, v) in [
            ("capacity", "61\n"),
            ("status", "Charging\n"),
            ("voltage_now", "4051259\n"),
            ("current_now", "-1088378\n"),
        ] {
            std::fs::write(dir.join(f), v).unwrap();
        }
        let r = read(&dir, 5).unwrap();
        assert_eq!((r.capacity, r.charging, r.mv, r.ma, r.temp), (61, true, 4051, -1088, None));
        assert_eq!(details(&r), "4.05 V  ·  1088 mA  ·  4.4 W");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(read(&dir, 5).is_none());
    }

    #[test]
    fn the_draw_is_voltage_times_current_whatever_the_sign() {
        assert_eq!(s(1, 50, false).mw(), 3900 * 500 / 1000);
        let mut c = s(1, 50, true);
        c.ma = -500;
        assert_eq!(c.mw(), 1950);
        c.ma = 0;
        assert_eq!(c.mw(), 0);
    }

    #[test]
    fn the_graph_opens_on_the_smallest_range_that_shows_the_history_up_to_a_day() {
        let hours = |h: f32| (h * 3600.0) as u64;
        let got: Vec<u64> = [0.0, 0.2, 3.0, 3.1, 5.0, 10.0, 20.0, 47.0].iter().map(|h| RANGES[range_for(hours(*h))]).collect();
        assert_eq!(got, vec![3, 3, 3, 6, 6, 12, 24, 24]);
    }

    #[test]
    fn the_sleep_line_says_what_the_night_cost() {
        use crate::battery_estimate::Slept;
        let night = Slept { from: 0, to: 460 * 60, drop: 3 };
        assert_eq!(sleep_line(&night), "Last sleep: 3% in 7 h 40 min");
        let brick = Slept { from: 0, to: 10 * 3600, drop: 90 };
        assert_eq!(sleep_line(&brick), "Last sleep: 90% in 10 h");
        let nap = Slept { from: 0, to: 45 * 60, drop: 0 };
        assert_eq!(sleep_line(&nap), "Last sleep: under 1% in 45 min");
    }

    #[test]
    fn about_rounds_honestly() {
        assert_eq!(about(60), "about 5 min");
        assert_eq!(about(23 * 60), "about 20 min");
        assert_eq!(about(3600), "about 1 h");
        assert_eq!(about(3 * 3600 + 17 * 60), "about 3 h 20 min");
        assert_eq!(about(30 * 3600), "more than a day");
    }

    #[test]
    fn the_headline_says_the_rate_it_is_based_on() {
        let now = s(100, 50, false);
        let (h, sub) = describe(
            Some(&now),
            Some(&Estimate::Left {
                per_hour: 15.0,
                secs: 3 * 3600 + 20 * 60,
                over: 2400,
                basis: crate::battery_estimate::Basis::Slope,
            }),
        );
        assert_eq!(h, "About 3 h 20 min left");
        assert_eq!(sub, "At the current rate: 15% an hour, measured over the last 40 min.");
        let (h, _) = describe(
            Some(&now),
            Some(&Estimate::Left {
                per_hour: 1.5,
                secs: 40 * 3600,
                over: 2400,
                basis: crate::battery_estimate::Basis::Slope,
            }),
        );
        assert_eq!(h, "More than a day left");
        let (_, sub) = describe(Some(&now), Some(&Estimate::Left { per_hour: 30.0, secs: 6 * 3600, over: 2400, basis: crate::battery_estimate::Basis::Curve }));
        assert_eq!(sub, "Based on how this battery drains, measured over the last 40 min.", "no rate that doesn't add up");
        let (h, sub) = describe(
            Some(&s(100, 50, true)),
            Some(&Estimate::Charging {
                full_in: Some(45 * 60),
                per_hour: 66.0,
            }),
        );
        assert_eq!(h, "Full in about 45 min");
        assert!(sub.starts_with("On the charger"), "{sub}");
        let (h, sub) = describe(Some(&now), Some(&Estimate::NotEnough { have: 600 }));
        assert_eq!(h, "Not enough data yet");
        assert!(sub.contains("20 min") && sub.contains("10 min so far"), "{sub}");
        assert_eq!(describe(None, None).0, "No battery found");
        // From the draw: "about" in the headline, the draw it is based on under it.
        let (h, sub) = describe(Some(&now), Some(&Estimate::Left { per_hour: 17.0, secs: 90 * 60, over: 600, basis: Basis::Draw { ma: 850 } }));
        assert_eq!(h, "About 1 h 30 min left");
        assert_eq!(sub, "At the current draw of 850 mA, averaged over the last 10 min.");
        // The draw just changed: a clear line, no hours.
        let (h, sub) = describe(Some(&now), Some(&Estimate::Changed));
        assert_eq!(h, "Not enough data yet");
        assert!(sub.contains("draw just changed"), "{sub}");
        // Every state has words in both lines, never a blank.
        for est in [None, Some(Estimate::Changed), Some(Estimate::NotEnough { have: 0 }), Some(Estimate::Full), Some(Estimate::PluggedIn)] {
            let (h, sub) = describe(Some(&now), est.as_ref());
            assert!(!h.trim().is_empty() && !sub.trim().is_empty(), "{est:?}");
        }
    }

    /// The battery's size: what the gauge learned first, else the design; none for a missing, empty or garbage file.
    #[test]
    fn the_batterys_size_comes_from_the_gauge_when_it_is_a_real_one() {
        let dir = TestDir::new("battery-size");
        assert_eq!(full_mah(&dir), None, "no files");
        std::fs::write(dir.join("charge_full_design"), "5000000\n").unwrap();
        assert_eq!(full_mah(&dir), Some(5000), "the RG556's design size");
        std::fs::write(dir.join("charge_full"), "4730000\n").unwrap();
        assert_eq!(full_mah(&dir), Some(4730), "what it learned");
        for garbage in ["", "abc", "-1", "0", "120000000"] {
            std::fs::write(dir.join("charge_full"), garbage).unwrap();
            assert_eq!(full_mah(&dir), Some(5000), "charge_full {garbage:?}: the design size");
        }
        std::fs::write(dir.join("charge_full_design"), "0").unwrap();
        assert_eq!(full_mah(&dir), None, "no plausible size");
    }

    /// The Mini V2 on the charger, charging stopped early: the kernel says "Full" at 58 %. Every place that shows the
    /// battery says plugged in, not full, and the low-battery warning still knows a charger is there.
    #[test]
    fn a_full_status_at_58_reads_as_plugged_in_everywhere() {
        let dir = TestDir::new("battery-held");
        std::fs::write(dir.join("capacity"), "58\n").unwrap();
        std::fs::write(dir.join("status"), "Full\n").unwrap();
        let now = read(&dir, 1_000_000).unwrap();
        assert!(now.held() && now.plugged() && !now.charging, "{now:?}");
        let est = crate::battery_estimate::estimate(&[now], now.t);
        assert_eq!(est, Some(Estimate::PluggedIn));
        assert_eq!(headline(est.as_ref()), "Plugged in", "the Battery page");
        assert_eq!(describe(Some(&now), est.as_ref()), ("Plugged in".to_string(), "On the charger, not charging at the moment.".to_string()));
        let corner = crate::status_corner::parse_battery(Some("58"), Some("Full")).unwrap();
        assert_eq!(crate::power_menu::battery_line(Some(corner)).time, "", "the power menu: the level, never \"Charging\"");
        let qs = crate::system_ctl::Battery { percent: 58, charge: crate::system_ctl::parse_charge("Full") };
        assert_eq!(qs.label(), "58%, plugged in");
        let corner = crate::status_corner::parse_battery(Some("58"), Some("Full")).unwrap();
        assert_eq!(corner.label(), "58%", "the status corner: the level, no charging mark");
        assert!(crate::low_battery::read(&dir).unwrap().external_power, "no low-battery warning on the charger");
        // Really full stays "Full".
        std::fs::write(dir.join("capacity"), "100\n").unwrap();
        let full = read(&dir, 1_000_000).unwrap();
        assert!(!full.held());
        assert_eq!(headline(crate::battery_estimate::estimate(&[full], full.t).as_ref()), "Full");
        assert_eq!(crate::system_ctl::Battery { percent: 100, charge: crate::system_ctl::Charge::Full }.label(), "Full");
    }

    /// The RG35XX Plus (axp717) on the charger at 100 % says "Not charging", not "Full": 18 hours of it on 23.11.2026
    /// (its sensors.log) were history "on battery" with no drain, which pulled every rate down and made the Battery page
    /// promise hours that weren't there. The kernel's "Not charging" means the charger is in and isn't charging, as
    /// `low_battery` always read it: every place that shows the battery says so.
    #[test]
    fn not_charging_reads_as_on_the_charger_everywhere() {
        let dir = TestDir::new("battery-not-charging");
        std::fs::write(dir.join("capacity"), "100\n").unwrap();
        std::fs::write(dir.join("status"), "Not charging\n").unwrap();
        let full = read(&dir, 1_000_000).unwrap();
        assert!(full.plugged() && !full.charging, "{full:?}");
        assert_eq!(headline(crate::battery_estimate::estimate(&[full], full.t).as_ref()), "Full");
        let qs = crate::system_ctl::Battery { percent: 100, charge: crate::system_ctl::parse_charge("Not charging") };
        assert_eq!(qs.label(), "Full", "quick settings");
        std::fs::write(dir.join("capacity"), "40\n").unwrap();
        let held = read(&dir, 1_000_000).unwrap();
        assert!(held.held() && held.plugged(), "{held:?}");
        assert_eq!(headline(crate::battery_estimate::estimate(&[held], held.t).as_ref()), "Plugged in");
        let qs = crate::system_ctl::Battery { percent: 40, charge: crate::system_ctl::parse_charge("Not charging") };
        assert_eq!(qs.label(), "40%, plugged in", "quick settings");
        assert!(crate::low_battery::read(&dir).unwrap().external_power, "the low-battery guard read it so already");
    }

    /// The RG Rotate (beebono's ROCKNIX-T618) says "Not charging" on battery too: at 76 % it drew 233 mA with the cable
    /// out (01.12.2026), and its two charger supplies, the AW32257 (`aw32257-0`) and the USB-C port (`tcpm-source-psy-…`),
    /// both read `online` 0. That is the battery, with a time left, not "Plugged in"; with the port online it is the charger.
    /// The supplies are the device's own (device-ro2.txt of that day); a peripheral's battery (a DualSense, `ps-controller-battery-<its address>`,
    /// "Full") is not the handheld's.
    #[test]
    fn the_rg_rotates_not_charging_with_its_chargers_offline_is_the_battery() {
        let root = TestDir::new("battery-rotate-not-charging");
        let supply = |name: &str, files: &[(&str, &str)]| {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in files {
                std::fs::write(d.join(f), format!("{v}\n")).unwrap();
            }
            d
        };
        let dir = supply("battery", &[("type", "Battery"), ("capacity", "76"), ("status", "Not charging"), ("voltage_now", "3954000"), ("current_now", "-233000"), ("charge_full_design", "1900000")]);
        supply("aw32257-0", &[("type", "USB"), ("online", "0"), ("status", "Not charging")]);
        let port = supply("tcpm-source-psy-sc2730-pd.6.auto", &[("type", "USB"), ("online", "0")]);
        supply("ps-controller-battery-test", &[("type", "Battery"), ("scope", "Device"), ("status", "Full")]);

        assert_eq!(read_charge(&dir), Charge::Discharging);
        let s = read(&dir, 1_000_000).unwrap();
        assert!(!s.plugged() && s.ma == -233, "{s:?}");
        // Half an hour of these samples: a time left from the draw against the charge left (76 % of 1900 mAh at 233 mA,
        // about 6 h 10 min), as the Battery page computes it with the gauge's size.
        let history: Vec<Sample> = (0..=30).map(|m| Sample { t: 1_000_000 + m * 60, ..s }).collect();
        let gauge = crate::battery_estimate::Gauge { full_mah: full_mah(&dir), sleep_tag: None };
        assert_eq!(gauge.full_mah, Some(1900));
        let est = crate::battery_estimate::estimate_full(&history, history.last().unwrap().t, None, gauge);
        let Some(Estimate::Left { secs, basis: Basis::Draw { ma }, .. }) = est else { panic!("a time left from the draw: {est:?}") };
        assert!((5.5..=7.0).contains(&(secs as f32 / 3600.0)) && (200..=260).contains(&ma), "{secs} s at {ma} mA");
        assert!(!crate::low_battery::read(&dir).unwrap().external_power, "the low-battery guard watches it");

        std::fs::write(port.join("online"), "1\n").unwrap();
        assert_eq!(read_charge(&dir), Charge::Discharging, "a port contract alone with the charger off: still the battery");
        std::fs::write(root.join("aw32257-0").join("online"), "1\n").unwrap();
        assert_eq!(read_charge(&dir), Charge::Full, "the cable in: plugged in, not charging");
    }

    /// Writes one supply folder per (name, files) under a fresh `power_supply` root; returns the root.
    fn supplies(name: &str, layout: &[(&str, &[(&str, &str)])]) -> TestDir {
        let root = TestDir::new(name);
        for (supply, files) in layout {
            let d = root.join(supply);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in *files {
                std::fs::write(d.join(f), format!("{v}\n")).unwrap();
            }
        }
        root
    }

    /// The Mini V2 (ROCKNIX SM8250 20261001) said "charging" with no charger in. Read on the
    /// device at 00:04 and 00:05 (uptime 1:18): the battery's `status` "Charging" while its level fell (41 % at 23:35,
    /// 33 % now) and `current_now` was positive (this gauge: positive = on battery); the charger `pm8150b-charger`
    /// `online` 0 and "Discharging" ("Apsd not ready" in dmesg); the USB-C port `tcpm-source-psy-…` `online` 1 with a
    /// 5 V/3 A contract, a partner seen since 521 s and `vbus=0` in its log. ROCKNIX's `qcom_fg` hands back the
    /// charger status it cached, so "Charging" stuck; the port's contract made pocket-ui believe it. Nothing caught it:
    /// the 25.11. fixture had the port offline, and the RG Rotate's fixture called the port alone "plugged in".
    #[test]
    fn the_mini_v2_with_its_charger_offline_is_on_battery_whatever_the_port_says() {
        let port = "tcpm-source-psy-c440000.spmi:pmic@2:typec@1500";
        let root = supplies(
            "battery-miniv2-0512",
            &[
                ("battery", &[("type", "Battery"), ("status", "Charging"), ("capacity", "33"), ("present", "1"), ("current_now", "380859"), ("voltage_now", "3762685"), ("charge_full_design", "3850000")]),
                ("pm8150b-charger", &[("type", "USB"), ("online", "0"), ("status", "Discharging"), ("current_now", "0"), ("voltage_now", "0"), ("usb_type", "[Unknown] SDP DCP CDP"), ("health", "Good")]),
                ("ps-controller-battery-00:00:00:00:00:01", &[("type", "Battery"), ("status", "Full"), ("capacity", "100"), ("present", "1"), ("scope", "Device")]),
                (port, &[("type", "USB"), ("online", "1"), ("current_now", "3000000"), ("voltage_now", "5000000"), ("usb_type", "C [PD] PD_PPS PD_SPR_AVS PD_PPS_SPR_AVS")]),
            ],
        );
        let dir = root.join("battery");

        assert_eq!(read_charge(&dir), Charge::Discharging);
        let now = read(&dir, 1_000_000).unwrap();
        assert!(!now.plugged() && now.capacity == 33 && now.ma == 380, "{now:?}");
        let corner = crate::status_corner::read(&root.join("no-net"), &dir).battery.unwrap();
        assert_eq!(corner.label(), "33%", "the status corner: no charging mark");
        let level = crate::low_battery::read(&dir).unwrap();
        assert!(!level.external_power, "the low-battery warning and auto-off watch it");
        assert_eq!(crate::auto_off::decide(false, Some(level)), crate::auto_off::Verdict::SwitchOff);
        assert_eq!(crate::charge_screen::read_battery(&dir).unwrap().plugged, Some(false));
        // Its 40 minutes as the history has them (41 % to 33 % at about 380 mA): a time left, not "Charging".
        let history: Vec<Sample> = (0..=40).map(|m| Sample { t: 1_000_000 + m * 60, capacity: 41 - (m / 5) as u8, ..now }).collect();
        let gauge = crate::battery_estimate::Gauge { full_mah: full_mah(&dir), sleep_tag: None };
        let est = crate::battery_estimate::estimate_full(&history, history.last().unwrap().t, None, gauge);
        assert!(matches!(est, Some(Estimate::Left { .. })), "{est:?}");
        assert!(headline(est.as_ref()).ends_with(" left"), "{}", headline(est.as_ref()));

        // The charger in: charging again, also through the SMB5's raw plug-in bit.
        for online in ["1", "16"] {
            std::fs::write(root.join("pm8150b-charger").join("online"), online).unwrap();
            assert_eq!(read_charge(&dir), Charge::Charging, "pm8150b-charger online {online}");
            assert!(crate::low_battery::read(&dir).unwrap().external_power);
        }
    }

    /// The same rule on every handheld family's real supplies: a charger off is the battery even when the battery's
    /// `status` is stuck at "Charging"; a charger on is the charger; a Type-C port's contract never outvotes an offline
    /// charger, and only counts where there is no charger supply to ask.
    #[test]
    fn every_familys_charger_decides_over_a_stuck_status_and_the_port() {
        // (family, battery folder, charger folder, port folder)
        let families: &[(&str, &str, &str, Option<&str>)] = &[
            ("Mini V2 / SM8250", "battery", "pm8150b-charger", Some("tcpm-source-psy-c440000.spmi:pmic@2:typec@1500")),
            ("RG Rotate / T618", "battery", "aw32257-0", Some("tcpm-source-psy-sc2730-pd.6.auto")),
            ("RG556", "battery", "aw32257", None),
            ("H700", "battery", "axp20x-usb", None),
            ("Brick", "axp2202-battery", "axp2202-usb", None),
            ("RK3566", "rk817-battery", "rk817-charger", None),
        ];
        for (k, &(family, battery, charger, port)) in families.iter().enumerate() {
            let mut layout: Vec<(&str, &[(&str, &str)])> = vec![
                (battery, &[("type", "Battery"), ("capacity", "50"), ("status", "Charging")]),
                (charger, &[("type", "USB"), ("online", "0")]),
            ];
            if let Some(port) = port {
                layout.push((port, &[("type", "USB"), ("online", "1")]));
            }
            let root = supplies(&format!("battery-family-{k}"), &layout);
            let dir = root.join(battery);
            let set = |name: &str, file: &str, v: &str| std::fs::write(root.join(name).join(file), v).unwrap();

            assert_eq!(read_charge(&dir), Charge::Discharging, "{family}: charger off, status stuck at Charging");
            set(charger, "online", "1");
            assert_eq!(read_charge(&dir), Charge::Charging, "{family}: charger on");
            set(battery, "status", "Full");
            assert_eq!(read_charge(&dir), Charge::Full, "{family}: charger on, full");
            set(charger, "online", "0");
            assert_eq!(read_charge(&dir), Charge::Discharging, "{family}: unplugged at full");
            if let Some(port) = port {
                set(port, "online", "0");
                set(battery, "status", "Charging");
                assert_eq!(read_charge(&dir), Charge::Discharging, "{family}: everything off");
            }
        }

        // A charger whose `online` can't be read (an I/O error) says nothing: the port counts again, as before.
        let root = supplies("battery-charger-unreadable", &[("battery", &[("type", "Battery"), ("capacity", "50"), ("status", "Charging")]), ("pm8150b-charger", &[("type", "USB")]), ("tcpm-source-psy-x", &[("type", "USB"), ("online", "1")])]);
        std::fs::create_dir(root.join("pm8150b-charger").join("online")).unwrap(); // there, but reading it fails
        assert_eq!(read_charge(&root.join("battery")), Charge::Charging, "unreadable charger, port online");
        std::fs::write(root.join("tcpm-source-psy-x").join("online"), "0").unwrap();
        assert_eq!(read_charge(&root.join("battery")), Charge::Discharging, "unreadable charger, port offline");

        // A device whose only input supply is the Type-C port: its contract is all there is to go by.
        let root = supplies("battery-port-only", &[("battery", &[("type", "Battery"), ("capacity", "50"), ("status", "Charging")]), ("tcpm-source-psy-x", &[("type", "USB"), ("online", "1")])]);
        let dir = root.join("battery");
        assert_eq!(read_charge(&dir), Charge::Charging, "port only, online");
        std::fs::write(root.join("tcpm-source-psy-x").join("online"), "0").unwrap();
        assert_eq!(read_charge(&dir), Charge::Discharging, "port only, offline");
        // No `online` anywhere: the battery's own status.
        let root = supplies("battery-status-only", &[("battery", &[("type", "Battery"), ("capacity", "50"), ("status", "Charging")])]);
        assert_eq!(read_charge(&root.join("battery")), Charge::Charging);
    }

    #[test]
    fn a_draw_reads_as_a_sentence() {
        let d = Draw {
            tag: Some("ps2".into()),
            per_hour: 9.2,
            watts: None,
            minutes: 90,
            last: 0,
        };
        assert_eq!(draw_line("PS2", &d, None), "PS2 uses about 9% an hour");
        assert_eq!(
            draw_line("PS2", &d, Some(50)),
            "PS2 uses about 9% an hour  ·  about 5 h 30 min left at that rate"
        );
        let d = Draw {
            tag: None,
            per_hour: 6.0,
            watts: Some(1.64),
            minutes: 90,
            last: 0,
        };
        assert_eq!(draw_line("Menus", &d, None), "Menus use about 6% an hour, 1.6 W");
    }

    #[test]
    fn graph_paints_without_panicking() {
        let mut buf = vec![0u32; 400 * 300];
        let mut c = Canvas::new(&mut buf, 400, 300);
        let mut text = Text::new();
        let now = 100_000;
        let v: Vec<Sample> = (0..200).map(|m| s(now - 12_000 + m * 60, (90 - m / 4) as u8, m > 150)).collect();
        paint_graph(&mut c, &mut text, &v, now, 6, (40, 20, 340, 220));
        paint_graph(&mut c, &mut text, &[], now, 3, (40, 20, 340, 220));
        assert!(buf.iter().any(|p| *p == LINE));
    }

    #[test]
    fn the_graph_leaves_a_gap_empty_and_draws_no_line_across_it() {
        let mut buf = vec![0u32; 1000 * 300];
        let mut c = Canvas::new(&mut buf, 1000, 300);
        let mut text = Text::new();
        let now = 200_000;
        // 3 h of samples, 6 h of nothing, 3 h of samples, over a 12 h graph from x = 0 (60 px an hour... 80 px).
        let mut v: Vec<Sample> = (0..180).map(|m| s(now - 12 * 3600 + m * 60, 90, false)).collect();
        v.extend((0..180).map(|m| s(now - 3 * 3600 + m * 60, 40, false)));
        paint_graph(&mut c, &mut text, &v, now, 12, (0, 20, 960, 240));
        let col = |gx: usize| (0..300).any(|gy| buf[gy * 1000 + gx] == LINE);
        // The middle of the 6 h hole (hour 6 of 12) has no line, both ends have.
        assert!(!col(480), "no line across the gap");
        assert!(col(60) && col(900));
        // ... and the hole is marked: a hatch of faint lines, not plain black.
        assert!(buf[100 * 1000 + 480] != 0, "the gap is hatched");
        assert!(buf[100 * 1000 + 485] == 0, "between the hatch lines it is empty");
    }
}
