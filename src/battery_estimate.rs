//! What the battery history means in time: how long is left at the current rate, how long until full,
//! and what each system costs per hour.
//!
//! The estimate is data-honest. It needs 20 minutes on battery without a break and a drop of two points
//! before it says anything, otherwise "not enough data yet". The rate is the slope of `capacity` over the
//! newest run of samples (up to 90 minutes), a least-squares line so the gauge's whole numbers don't
//! matter, weighted so that every 20 minutes further back count half as much (half-life 20 min):
//! a game started ten minutes ago shows in the estimate, a long idle spell doesn't hold it back.
//!
//! A run ends at a gap in the samples (the device slept: what happened across the gap is not a rate), at
//! a change between battery and charger, and at a jump of the gauge (recalibration, a battery that
//! relearns its charge) that no real drain produces within three minutes. The first sample after waking
//! is therefore "not enough data yet", and a jump never ends up in a rate.
//!
//! Where the gauge reports its current and the battery's size (`charge_full` or `charge_full_design`, read once by the
//! sampler: `battery_history::full_mah`), the time left comes from the draw instead: the current of the newest samples,
//! averaged with a time constant of three minutes ([`draw_now`]), against the charge left (the percentage of the battery's
//! size, down to the low-battery switch-off). A game started three minutes ago shows in the time left, where the slope
//! of the whole-number percentage takes most of an hour to follow (30.11.2026: the RG556 at 28 % in a PS2 game said
//! "more than 5 h" left, it lasted about an hour and a half). The sign of `current_now` differs between gauges (the
//! Mini V2's reads positive on battery, the RG556's negative): on battery any current is draw, so only its size counts.
//!
//! The slope stays the method where the gauge doesn't say both. When the samples carry a current, a slope is only shown
//! while the draw of the last minutes agrees with the draw over the slope's samples ([`MAX_DRAW_CHANGE`]); a draw that
//! changed a lot (a game started after an hour in the menus) says so instead of an old rate's hours.

use crate::battery::Sample;
use crate::battery_history::{History, GAP, KEEP, SLEEP_TAG};

/// At least this much continuous time on battery before there is a time left.
pub const MIN_SPAN: u64 = 20 * 60;
/// ... and a drop of this many points, or the rate is a rounding.
const MIN_DROP: f32 = 2.0;
/// Below this many points an hour nothing is said about hours left.
const MIN_RATE: f32 = 0.3;
/// While charging the capacity moves fast, so a few minutes tell enough.
const CHARGE_MIN_SPAN: u64 = 6 * 60;
const CHARGE_MIN_RISE: f32 = 3.0;
/// The newest samples used, at most.
const WINDOW: u64 = 90 * 60;
/// How much older samples count less: after this many seconds a sample counts half.
const HALF_LIFE: f64 = 20.0 * 60.0;
/// Two neighbouring samples further apart in capacity than this are not one continuous drain or charge.
const JUMP: i32 = 6;
/// A system needs this much time on battery before its rate is shown.
const DRAW_MIN: u64 = 15 * 60;
/// A sleep shorter than this says nothing: the gauge counts whole points.
pub const SLEEP_MIN: u64 = 30 * 60;
/// A sleep that ended longer ago than this is old news.
pub const SLEEP_SHOWN: u64 = 24 * 3600;
/// The draw's average: a sample this many seconds older counts 1/e as much (an exponential moving average).
const DRAW_TAU: f64 = 3.0 * 60.0;
/// Samples further back than this don't count for the draw now.
const DRAW_LOOK: u64 = 15 * 60;
/// The draw needs this much continuous time on battery and this many samples with a current.
const DRAW_MIN_SPAN: u64 = 3 * 60;
const DRAW_MIN_SAMPLES: usize = 3;
/// A draw outside this (mA) is not a reading to build hours on (a gauge that reports 0 or garbage).
const DRAW_MA: std::ops::RangeInclusive<f64> = 30.0..=8000.0;
/// The newest reading with a current must be at most this old.
const DRAW_FRESH: u64 = 3 * 60;
/// The samples must have fallen this many points on battery with a current before the size per point is learned.
const LEARN_DROP: i32 = 10;
/// The learned size counts only within this factor of the reported one (the Pocket 5's 5,000 mAh for 3,850 is 1.3).
const LEARN_FACTOR: std::ops::RangeInclusive<f64> = 0.8..=1.4;
/// A battery size outside this (mAh) is not one.
pub const FULL_MAH: std::ops::RangeInclusive<u32> = 500..=30_000;
/// The slope is shown only while the draw now is within this factor of the draw over the slope's samples.
pub const MAX_DRAW_CHANGE: f64 = 1.6;

/// How a time left was worked out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Basis {
    /// The slope of the gauge's percentage.
    Slope,
    /// This Pocket's own discharge curve (`battery_curve`): the seconds don't follow the points an hour.
    Curve,
    /// The gauge's current, averaged over the last minutes, against the charge left: `ma` the average draw.
    Draw { ma: u32 },
}

/// What can honestly be said about the time left.
#[derive(Clone, Debug, PartialEq)]
pub enum Estimate {
    /// On battery: the drain in points an hour over `over` seconds, and the seconds until the switch-off (or empty) at
    /// that rate, worked out as `basis` says.
    Left {
        per_hour: f32,
        secs: u64,
        over: u64,
        basis: Basis,
    },
    /// On battery with enough samples, but the draw changed a lot in the last minutes (a game started): the slope over
    /// the samples before would say hours that no longer hold, so nothing until it has caught up.
    Changed,
    /// Charging, with the time until full when the rise could be measured.
    Charging {
        full_in: Option<u64>,
        per_hour: f32,
    },
    Full,
    /// On the charger and not charging below full: the kernel says "Full" when charging stopped early (the Mini V2
    /// at 58 %), see [`Sample::held`](crate::battery::Sample::held).
    PluggedIn,
    /// Not enough samples on battery yet; `have` seconds of the [`MIN_SPAN`] needed.
    NotEnough {
        have: u64,
    },
}

/// Whether `a` → `b` is one stretch of drain or charge: no gap, no change between battery and charger, no jump of the gauge.
pub fn continuous(a: &Sample, b: &Sample) -> bool {
    b.t.saturating_sub(a.t) <= GAP && a.plugged() == b.plugged() && (a.capacity as i32 - b.capacity as i32).abs() <= JUMP
}

/// The newest run of samples in one state (all on battery, or all plugged in) without gaps or jumps, within `WINDOW`.
fn recent_run(samples: &[Sample]) -> &[Sample] {
    let Some(last) = samples.last() else { return &[] };
    let mut start = samples.len() - 1;
    while start > 0 && continuous(&samples[start - 1], &samples[start]) && samples[start - 1].t + WINDOW >= last.t {
        start -= 1;
    }
    &samples[start..]
}

/// Weighted least-squares slope of capacity over time, in points per hour; newer samples count more.
fn slope(run: &[Sample]) -> f32 {
    slope_of(run, |s| s.capacity as f64)
}

/// The same for any reading of the samples (`battery_curve::Curve::usable`).
fn slope_of(run: &[Sample], value: impl Fn(&Sample) -> f64) -> f32 {
    let last = run[run.len() - 1].t as f64;
    let (mut sw, mut sx, mut sy) = (0.0, 0.0, 0.0);
    let point = |s: &Sample| ((s.t as f64 - last) / 3600.0, value(s), 0.5f64.powf((last - s.t as f64) / HALF_LIFE));
    for s in run {
        let (x, y, w) = point(s);
        sw += w;
        sx += w * x;
        sy += w * y;
    }
    let (mx, my) = (sx / sw, sy / sw);
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for s in run {
        let (x, y, w) = point(s);
        sxy += w * (x - mx) * (y - my);
        sxx += w * (x - mx) * (x - mx);
    }
    if sxx > 0.0 {
        (sxy / sxx) as f32
    } else {
        0.0
    }
}

/// The estimate with the straight line through the percentages (no curve learned yet).
pub fn estimate(samples: &[Sample], now: u64) -> Option<Estimate> {
    estimate_with(samples, now, None)
}

/// The estimate; with `curve` (this Pocket's own discharge curve, once it knows enough) the time left is the usable
/// charge left at the rate it went over the same samples, down to the low-battery switch-off, instead of a straight
/// line through the gauge's points. The checks that there is enough to say stay the gauge's.
pub fn estimate_with(samples: &[Sample], now: u64, curve: Option<&crate::battery_curve::Curve>) -> Option<Estimate> {
    estimate_full(samples, now, curve, Gauge::default())
}

/// What the gauge says beyond the samples, for [`estimate_full`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gauge {
    /// The battery's size in mAh as the gauge reports it (`battery::full_mah`), None when it doesn't.
    pub full_mah: Option<u32>,
    /// The history's tag number for samples taken asleep (`battery_history::History::sleep_tag`): their current is the
    /// sleep's, not the play's, so the draw now starts after them.
    pub sleep_tag: Option<u8>,
}

/// The estimate as the Battery page shows it. Where the samples carry a current and the battery's size is known (learned
/// from the samples, [`mah_per_point`], or else the gauge's `gauge.full_mah`), the time left is the charge left at the
/// draw of the last minutes ([`draw_now`]); otherwise [`estimate_with`]'s slope, shown only while it agrees with the
/// draw where the samples carry one.
pub fn estimate_full(samples: &[Sample], now: u64, curve: Option<&crate::battery_curve::Curve>, gauge: Gauge) -> Option<Estimate> {
    let last = samples.last()?;
    if now.saturating_sub(last.t) > GAP {
        return Some(Estimate::NotEnough { have: 0 });
    }
    if last.held() {
        return Some(Estimate::PluggedIn);
    }
    if last.full {
        return Some(Estimate::Full);
    }
    let run = recent_run(samples);
    let span = last.t - run[0].t;
    let change = last.capacity as f32 - run[0].capacity as f32;
    let rate = slope(run);
    if last.charging {
        let ok = span >= CHARGE_MIN_SPAN && change >= CHARGE_MIN_RISE && rate > 1.0;
        let full_in = ok.then(|| ((100.0 - last.capacity as f32).max(0.0) / rate * 3600.0) as u64);
        return Some(Estimate::Charging {
            full_in,
            per_hour: rate.max(0.0),
        });
    }
    // The draw is the play's: what came before the newest sample taken asleep (light sleep: the screen off) is not.
    let awake = match gauge.sleep_tag.filter(|t| *t != 0) {
        Some(tag) => &run[run.iter().rposition(|s| s.tag == tag).map_or(0, |i| i + 1)..],
        None => run,
    };
    // Only a gauge that reports the battery's size (a known capacity) gets the time from the draw. The size its points
    // stand for is then learned from the samples where they allow (the gauge's own scale, which is what the switch-off
    // goes by; the Pocket 5 and Flip 2 report a 3,850 mAh design for a 5,000 mAh cell), else the reported one.
    let plausible = |f: &f64| (*FULL_MAH.start() as f64..=*FULL_MAH.end() as f64).contains(f);
    let size = gauge
        .full_mah
        .map(f64::from)
        .filter(plausible)
        .map(|reported| {
            // A learned size far from the reported one is a flat stretch of the gauge, not the battery (Sol 01.12.2026:
            // 18 % to 8 % at 423 mA and 3 points an hour taught 14,100 mAh for a 5,000 mAh battery, 8 h instead of 2.8 h).
            let near = reported * LEARN_FACTOR.start()..=reported * LEARN_FACTOR.end();
            mah_per_point(samples).map(|p| p * 100.0).filter(|l| near.contains(l)).unwrap_or(reported)
        });
    if let Some(full) = size {
        if let Some((ma, over)) = draw_now(awake) {
            // Down to the low-battery switch-off: what is below it is not play time.
            let left = last.capacity.saturating_sub(crate::low_battery::limits().critical) as f64 / 100.0 * full;
            return Some(Estimate::Left {
                per_hour: (ma / full * 100.0) as f32,
                secs: (left / ma * 3600.0) as u64,
                over,
                basis: Basis::Draw { ma: ma.round() as u32 },
            });
        }
    }
    if span < MIN_SPAN || -change < MIN_DROP || -rate < MIN_RATE {
        return Some(Estimate::NotEnough { have: span });
    }
    // A slope over samples whose draw differs a lot from the draw now (a game started after the menus) says hours that
    // no longer hold.
    if let (Some((now_ma, _)), Some(then_ma)) = (draw_now(awake), draw_over(run)) {
        let ratio = now_ma / then_ma;
        if !(1.0 / MAX_DRAW_CHANGE..=MAX_DRAW_CHANGE).contains(&ratio) {
            return Some(Estimate::Changed);
        }
    }
    // The usable charge left and the rate it went at, through the curve; nothing when the curve knows too little.
    let by_curve = curve.filter(|c| c.usable(last.capacity).is_some()).and_then(|c| {
        let usable = |s: &Sample| c.usable(s.capacity).unwrap_or(0.0) as f64;
        let rate = slope_of(run, usable);
        (rate < 0.0).then(|| (usable(last) as f32 / -rate * 3600.0) as u64)
    });
    Some(Estimate::Left {
        per_hour: -rate,
        // Without a curve: the straight line down to the low-battery switch-off, not to 0 %.
        secs: by_curve.unwrap_or((last.capacity.saturating_sub(crate::low_battery::limits().critical) as f32 / -rate * 3600.0) as u64),
        over: span,
        basis: if by_curve.is_some() { Basis::Curve } else { Basis::Slope },
    })
}

/// The draw now in mA over a run on battery: the size of the current of its samples from the last [`DRAW_LOOK`], each
/// weighted by `exp(-age / DRAW_TAU)` (an exponential moving average over the minute samples, each itself the middle of
/// three reads: `battery_history::read_steady`), and the seconds it covers. None when the run is shorter than
/// [`DRAW_MIN_SPAN`], has fewer than [`DRAW_MIN_SAMPLES`] samples with a current, or the average is no plausible draw.
pub fn draw_now(run: &[Sample]) -> Option<(f64, u64)> {
    let last = run.last()?;
    if last.plugged() || last.t - run[0].t < DRAW_MIN_SPAN {
        return None;
    }
    // Each reading on its own must be a draw (one garbage reading of 99 A doesn't make a 4 A average), and the newest
    // must be recent: older readings don't stand for a gauge that stopped reporting.
    let recent: Vec<&Sample> = run.iter().filter(|s| s.t + DRAW_LOOK >= last.t && DRAW_MA.contains(&(s.ma.unsigned_abs() as f64))).collect();
    if recent.len() < DRAW_MIN_SAMPLES || recent.last().is_some_and(|s| last.t - s.t > DRAW_FRESH) {
        return None;
    }
    let (mut sw, mut sy) = (0.0, 0.0);
    for s in &recent {
        let w = (-((last.t - s.t) as f64) / DRAW_TAU).exp();
        sw += w;
        sy += w * s.ma.unsigned_abs() as f64;
    }
    let ma = sy / sw;
    Some((ma, last.t - recent[0].t))
}

/// The draw over the slope's samples, weighted as the slope weighs them; None unless at least half of them carry a
/// plausible current.
fn draw_over(run: &[Sample]) -> Option<f64> {
    let last = run.last()?.t as f64;
    let ok = |s: &&Sample| DRAW_MA.contains(&(s.ma.unsigned_abs() as f64));
    let with = run.iter().filter(ok).count();
    if with < DRAW_MIN_SAMPLES || with * 2 < run.len() {
        return None;
    }
    let (mut sw, mut sy) = (0.0, 0.0);
    for s in run.iter().filter(ok) {
        let w = 0.5f64.powf((last - s.t as f64) / HALF_LIFE);
        sw += w;
        sy += w * s.ma.unsigned_abs() as f64;
    }
    (sw > 0.0).then(|| sy / sw)
}

/// The charge one point of the gauge stood for, in mAh, over `samples`: the current drawn between neighbouring samples
/// on battery (no gap, jump or charger between them, both with a plausible current) against the points they fell. None
/// before the samples fell [`LEARN_DROP`] points that way: until then the gauge's own size stands in.
pub fn mah_per_point(samples: &[Sample]) -> Option<f64> {
    let ok = |s: &Sample| !s.plugged() && DRAW_MA.contains(&(s.ma.unsigned_abs() as f64));
    let (mut mah, mut drop) = (0.0, 0i32);
    for pair in samples.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if ok(a) && ok(b) && continuous(a, b) {
            mah += (a.ma.unsigned_abs() + b.ma.unsigned_abs()) as f64 / 2.0 * (b.t - a.t) as f64 / 3600.0;
            drop += a.capacity as i32 - b.capacity as i32;
        }
    }
    (drop >= LEARN_DROP).then(|| mah / drop as f64)
}

/// What one system (or the menus) costs: points an hour while it ran on battery, the average draw in
/// watts when the gauge reports it, and the minutes that was measured over.
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    /// The system id ("ps2"); None for the menus.
    pub tag: Option<String>,
    pub per_hour: f32,
    pub watts: Option<f32>,
    pub minutes: u64,
    /// When it last ran (unix seconds), to tell the game played last from the one played longest.
    pub last: u64,
}

/// The draw per system over the history's last 48 hours, the one that ran longest first. Only time on
/// battery counts, between neighbouring samples without a gap or jump and with the same system running;
/// a system with under 15 minutes of that or a drop under two points has no rate yet.
pub fn draws(h: &History, now: u64) -> Vec<Draw> {
    struct Sum {
        secs: u64,
        drop: i32,
        mw: u64,
        mw_n: u64,
        last: u64,
    }
    let mut sums: Vec<(u8, Sum)> = Vec::new();
    for pair in h.recent(now, KEEP).windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        // Asleep is no system's play; the Battery page has a line of its own for it (`last_sleep`).
        if a.tag != b.tag || a.plugged() || b.plugged() || !continuous(a, b) || h.tag(b) == Some(SLEEP_TAG) {
            continue;
        }
        let i = match sums.iter().position(|(t, _)| *t == b.tag) {
            Some(i) => i,
            None => {
                sums.push((
                    b.tag,
                    Sum {
                        secs: 0,
                        drop: 0,
                        mw: 0,
                        mw_n: 0,
                        last: 0,
                    },
                ));
                sums.len() - 1
            }
        };
        let sum = &mut sums[i].1;
        sum.secs += b.t - a.t;
        sum.last = b.t;
        sum.drop += a.capacity as i32 - b.capacity as i32;
        if b.ma != 0 && b.mv != 0 {
            sum.mw += b.mw() as u64;
            sum.mw_n += 1;
        }
    }
    let mut out: Vec<Draw> = sums
        .into_iter()
        .filter(|(_, s)| s.secs >= DRAW_MIN && s.drop >= MIN_DROP as i32)
        .filter_map(|(tag, s)| {
            let name = if tag == 0 { None } else { Some(h.tag_name(tag)?.to_string()) };
            Some(Draw {
                tag: name,
                per_hour: s.drop as f32 * 3600.0 / s.secs as f32,
                watts: (s.mw_n > 0).then(|| (s.mw / s.mw_n) as f32 / 1000.0),
                minutes: s.secs / 60,
                last: s.last,
            })
        })
        .collect();
    out.sort_by(|a, b| b.minutes.cmp(&a.minutes));
    out
}

/// One sleep: from its first sample to its last, both taken asleep (the sample at the wake is taken in the sleep).
#[derive(Clone, Debug, PartialEq)]
pub struct Slept {
    pub from: u64,
    pub to: u64,
    /// Points of charge it cost (0: under one point).
    pub drop: u8,
}

impl Slept {
    pub fn secs(&self) -> u64 {
        self.to - self.from
    }

    /// Points an hour.
    pub fn per_hour(&self) -> f32 {
        self.drop as f32 * 3600.0 / self.secs().max(1) as f32
    }
}

/// The newest sleep (light or deep: the screen off, the game paused) and what it cost, from the run of samples tagged
/// [`SLEEP_TAG`] at the history's end or before it; deep sleep leaves a gap inside the run, which counts here (it is
/// what the line is about). Says nothing when the newest sleep was short ([`SLEEP_MIN`]), ended over a day ago
/// ([`SLEEP_SHOWN`]), saw the charger (what it cost is unknown), or the gauge read more at its end than at its start.
/// A Pocket switched off while asleep (Switch off after sleeping, the battery guard) has no wake sample: its run ends
/// before the switch-off and is too short to show, never stretched over the time it was off.
pub fn last_sleep(h: &History, now: u64) -> Option<Slept> {
    let samples = h.recent(now, KEEP);
    let asleep = |s: &Sample| h.tag(s) == Some(SLEEP_TAG);
    let end = samples.iter().rposition(asleep)?;
    let mut start = end;
    while start > 0 && asleep(&samples[start - 1]) {
        start -= 1;
    }
    let run = &samples[start..=end];
    let (first, last) = (&run[0], &run[run.len() - 1]);
    if last.t - first.t < SLEEP_MIN || now.saturating_sub(last.t) > SLEEP_SHOWN || run.iter().any(Sample::plugged) || last.capacity > first.capacity {
        return None;
    }
    Some(Slept {
        from: first.t,
        to: last.t,
        drop: first.capacity - last.capacity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_790_000_000 / 60 * 60;

    fn s(t: u64, cap: f32, charging: bool) -> Sample {
        Sample {
            t,
            capacity: cap.round().clamp(0.0, 100.0) as u8,
            charging,
            full: false,
            mv: 3900,
            ma: 500,
            temp: None,
            tag: 0,
        }
    }

    /// A sample a minute for `minutes`, ending at `end`, falling (or, charging, rising) `per_hour` points an hour from `start`.
    fn curve(end: u64, minutes: u64, start: f32, per_hour: f32, charging: bool) -> Vec<Sample> {
        (0..=minutes)
            .map(|m| {
                let drift = per_hour * m as f32 / 60.0;
                s(end - (minutes - m) * 60, if charging { start + drift } else { start - drift }, charging)
            })
            .collect()
    }

    /// A history from `(minute offset from NOW, capacity, tag, charging)`.
    fn naps(points: &[(i64, u8, Option<&str>, bool)]) -> History {
        let mut h = History::new();
        for &(m, cap, tag, charging) in points {
            h.push(s((NOW as i64 + m * 60) as u64, cap as f32, charging), tag);
        }
        h
    }

    /// The Reddit wish (24.11.2026): "say on the device what it uses asleep". A night of deep sleep is two samples tagged
    /// asleep with the suspend's gap between them (the sleep's first sample, and the one taken at the wake).
    #[test]
    fn a_night_of_deep_sleep_is_one_sleep_across_its_gap() {
        let h = naps(&[(-600, 90, None, false), (-599, 90, Some(SLEEP_TAG), false), (-139, 87, Some(SLEEP_TAG), false), (-138, 87, None, false)]);
        let slept = last_sleep(&h, NOW).expect("a sleep");
        assert_eq!((slept.secs(), slept.drop), (460 * 60, 3));
        assert!((slept.per_hour() - 3.0 / (460.0 / 60.0)).abs() < 0.01);
    }

    /// Light sleep (the screen off, no suspend: the Brick, a Pocket whose suspend fails) is a run of minute samples.
    #[test]
    fn a_dark_screen_all_night_counts_as_a_sleep() {
        let mut points = vec![(-700, 97, None, false)];
        points.extend((0..600).map(|m| (-699 + m, (97 - m / 7) as u8, Some(SLEEP_TAG), false)));
        points.push((-99, 12, None, false));
        let slept = last_sleep(&naps(&points), NOW).expect("a sleep");
        assert_eq!(slept.drop, 85, "97 % down to 12 %");
        assert!((slept.per_hour() - 8.5).abs() < 0.2, "{}", slept.per_hour());
    }

    #[test]
    fn the_newest_sleep_is_the_one_shown() {
        let h = naps(&[(-900, 95, Some(SLEEP_TAG), false), (-800, 93, Some(SLEEP_TAG), false), (-799, 93, None, false), (-200, 80, Some(SLEEP_TAG), false), (-100, 79, Some(SLEEP_TAG), false)]);
        assert_eq!(last_sleep(&h, NOW).map(|s| s.drop), Some(1));
    }

    /// Nothing honest to say: too short, too long ago, on the charger meanwhile, the gauge higher afterwards, never asleep.
    #[test]
    fn a_sleep_says_nothing_when_its_cost_is_not_known() {
        let short = naps(&[(-20, 80, Some(SLEEP_TAG), false), (-1, 80, Some(SLEEP_TAG), false)]);
        assert_eq!(last_sleep(&short, NOW), None, "19 minutes");
        let old = naps(&[(-2000, 80, Some(SLEEP_TAG), false), (-1500, 78, Some(SLEEP_TAG), false), (-1499, 78, None, false)]);
        assert_eq!(last_sleep(&old, NOW), None, "ended 25 hours ago");
        let charged = naps(&[(-600, 40, Some(SLEEP_TAG), false), (-300, 70, Some(SLEEP_TAG), true), (-100, 100, Some(SLEEP_TAG), false)]);
        assert_eq!(last_sleep(&charged, NOW), None, "the charger in between");
        let rose = naps(&[(-600, 40, Some(SLEEP_TAG), false), (-100, 47, Some(SLEEP_TAG), false)]);
        assert_eq!(last_sleep(&rose, NOW), None, "a gauge that relearned its charge");
        assert_eq!(last_sleep(&naps(&[(-600, 40, None, false), (-1, 30, None, false)]), NOW), None, "never asleep");
    }

    /// Minutes asleep are no system's: before the sleep tag a game paused all night in light sleep showed as a cheap system.
    #[test]
    fn asleep_is_no_systems_draw() {
        let mut points: Vec<(i64, u8, Option<&str>, bool)> = (0..60).map(|m| (-200 + m, (90 - m / 6) as u8, Some("gba"), false)).collect();
        points.extend((0..100).map(|m| (-140 + m, (80 - m / 30) as u8, Some(SLEEP_TAG), false)));
        let tags: Vec<_> = draws(&naps(&points), NOW).into_iter().map(|d| d.tag).collect();
        assert_eq!(tags, vec![Some("gba".to_string())]);
    }

    /// A run of minute samples on battery: `(minutes, capacity at its start, points an hour, mA)` one after the other,
    /// ending at `end`; `ma` as the gauge reports it (the RG556's is negative on battery, the Mini V2's positive).
    fn draining(end: u64, parts: &[(u64, f32, f32, i32)]) -> Vec<Sample> {
        let total: u64 = parts.iter().map(|p| p.0).sum();
        let mut t = end - total * 60;
        let mut v = Vec::new();
        for &(minutes, start, per_hour, ma) in parts {
            for m in 0..minutes {
                let mut x = s(t, start - per_hour * m as f32 / 60.0, false);
                x.ma = ma;
                v.push(x);
                t += 60;
            }
        }
        let mut x = *v.last().unwrap();
        x.t = end;
        v.push(x);
        v
    }

    fn g(full_mah: u32) -> Gauge {
        Gauge { full_mah: Some(full_mah), sleep_tag: None }
    }

    fn hours(e: Option<Estimate>) -> f32 {
        match e {
            Some(Estimate::Left { secs, .. }) => secs as f32 / 3600.0,
            other => panic!("expected Left, got {other:?}"),
        }
    }

    /// Alex, 30.11.2026: the RG556 at 28 % in a PS2 game said "over 5 h" left; PS2 draws 800 to 900 mA from its
    /// 5000 mAh, about an hour and a half. Two hours in the menus and asleep at a few points an hour, then ten minutes of
    /// PS2: the slope of the percentage still saw the slow hours (the old code said 5 h 40 min). The draw of the last
    /// minutes against the charge left says about 1 h 30 min; without the battery's size the slope is not shown at all
    /// while the draw disagrees with it.
    #[test]
    fn the_rg556_in_a_ps2_game_at_28_percent_says_about_an_hour_and_a_half_never_5_h() {
        let v = draining(NOW, &[(110, 36.0, 3.5, -322_000 / 1000), (10, 29.6, 17.0, -850)]);
        assert_eq!(v.last().unwrap().capacity, 27, "{:?}", v.last());
        let by_draw = hours(estimate_full(&v, NOW, None, g(5000)));
        assert!((1.2..=1.8).contains(&by_draw), "{by_draw} h");
        let Some(Estimate::Left { basis: Basis::Draw { ma }, .. }) = estimate_full(&v, NOW, None, g(5000)) else { unreachable!() };
        assert!((800..=860).contains(&ma), "{ma} mA");
        // The slope alone says the old hours; with the currents in the samples it is not shown.
        let mut no_current = v.clone();
        no_current.iter_mut().for_each(|x| x.ma = 0);
        assert!(hours(estimate(&no_current, NOW)) > 4.0, "the slope's hours, the reason for the check");
        assert_eq!(estimate(&v, NOW), Some(Estimate::Changed), "the draw tripled: no slope's hours");
        assert_eq!(estimate_full(&v, NOW, None, Gauge::default()), Some(Estimate::Changed));
    }

    /// The draw follows a game within minutes: three minutes into it the time left has fallen most of the way.
    #[test]
    fn the_draw_follows_a_game_within_minutes() {
        let menus = hours(estimate_full(&draining(NOW, &[(30, 60.0, 6.0, -320)]), NOW, None, g(5000)));
        assert!((7.0..=10.0).contains(&menus), "{menus} h in the menus at 320 mA from 57 %");
        let three = hours(estimate_full(&draining(NOW, &[(30, 60.0, 6.0, -320), (3, 57.0, 17.0, -850)]), NOW, None, g(5000)));
        let ten = hours(estimate_full(&draining(NOW, &[(30, 60.0, 6.0, -320), (10, 57.0, 17.0, -850)]), NOW, None, g(5000)));
        assert!(three < 4.5 && three < menus * 0.6, "{three} h three minutes into the game");
        assert!((2.6..=3.6).contains(&ten), "{ten} h ten minutes into it (about 3.2 h at 850 mA)");
    }

    /// The Mini V2's gauge reads the current positive on battery: the same hours as the RG556's negative one.
    #[test]
    fn either_sign_of_current_is_draw_on_battery() {
        let neg = hours(estimate_full(&draining(NOW, &[(20, 80.0, 20.0, -1200)]), NOW, None, g(3850)));
        let pos = hours(estimate_full(&draining(NOW, &[(20, 80.0, 20.0, 1200)]), NOW, None, g(3850)));
        assert_eq!(neg, pos);
        // 74 % less the switch-off level (`low_battery::limits`) of 3850 mAh, at 1200 mA: about 2.3 h.
        assert!((2.1..=2.5).contains(&pos), "{pos}");
    }

    /// A gauge without a usable current or size falls back to the slope; too little on battery says so.
    #[test]
    fn no_current_or_no_size_falls_back_to_the_slope() {
        let steady = draining(NOW, &[(60, 80.0, 20.0, 0)]);
        let slope = estimate(&steady, NOW);
        assert!(matches!(slope, Some(Estimate::Left { basis: Basis::Slope, .. })), "{slope:?}");
        assert_eq!(estimate_full(&steady, NOW, None, g(5000)), slope, "no current: the slope");
        let garbage = draining(NOW, &[(60, 80.0, 20.0, 99_000)]);
        assert!(matches!(estimate_full(&garbage, NOW, None, g(5000)), Some(Estimate::Left { basis: Basis::Slope, .. })), "99 A is no draw");
        let tiny = draining(NOW, &[(60, 80.0, 20.0, 5)]);
        assert!(matches!(estimate_full(&tiny, NOW, None, g(5000)), Some(Estimate::Left { basis: Basis::Slope, .. })), "5 mA is no draw");
        let real = draining(NOW, &[(60, 80.0, 20.0, -700)]);
        for size in [None, Some(0), Some(100), Some(1_000_000)] {
            assert!(matches!(estimate_full(&real, NOW, None, Gauge { full_mah: size, sleep_tag: None }), Some(Estimate::Left { basis: Basis::Slope, .. })), "{size:?} mAh");
        }
        // Two minutes on battery: no draw yet, and no slope either.
        let woke = draining(NOW, &[(2, 50.0, 20.0, -700)]);
        assert_eq!(estimate_full(&woke, NOW, None, g(5000)), Some(Estimate::NotEnough { have: 120 }));
        assert_eq!(estimate_full(&[], NOW, None, g(5000)), None);
        // On the charger the current is no draw.
        let charging = curve(NOW, 20, 40.0, 60.0, true);
        assert!(matches!(estimate_full(&charging, NOW, None, g(5000)), Some(Estimate::Charging { .. })));
    }

    /// Sol review 01.12.2026: the Pocket 5 and Flip 2 report a 3,850 mAh design for a 5,000 mAh cell. Once the samples
    /// fell ten points with a current, the size comes from them (the gauge's own scale), not from the design.
    #[test]
    fn the_size_a_point_stands_for_is_learned_from_the_samples() {
        // Three hours at 850 mA falling 17 points an hour: 50 mAh a point, a 5,000 mAh battery.
        let v = draining(NOW, &[(180, 90.0, 17.0, 850)]);
        let per = mah_per_point(&v).expect("learned");
        assert!((45.0..=56.0).contains(&per), "{per} mAh a point");
        let learned = hours(estimate_full(&v, NOW, None, g(3850)));
        let at = v.last().unwrap().capacity as f32;
        assert!((learned - (at - 2.0) * 50.0 / 850.0).abs() < 0.3, "{learned} h at {at} %: the learned size, not the design's");
        // A flat stretch of the gauge (Sol 01.12.2026: 10 points at 423 mA in over three hours, 141 mAh a point) teaches
        // nothing: the reported size stands.
        let flat = draining(NOW, &[(200, 18.0, 3.0, -423)]);
        assert!(mah_per_point(&flat).unwrap() > 130.0);
        let mut later = flat.clone();
        later.extend(draining(NOW + 3600, &[(30, 50.0, 17.0, -850)]).into_iter().skip(1));
        let h = hours(estimate_full(&later, NOW + 3600, None, g(5000)));
        assert!(h < 3.0, "{h} h at 850 mA from about 46 %: the reported 5,000 mAh, not 14,100");
        // Too few points yet: the gauge's size stands in.
        assert_eq!(mah_per_point(&draining(NOW, &[(20, 60.0, 17.0, 850)])), None);
    }

    /// Sol review 01.12.2026: a quarter of an hour of light sleep at 60 mA, then one sample awake at 850 mA, said
    /// "about 8 h" from a 285 mA average. The draw starts after the sleep: three minutes awake first.
    #[test]
    fn the_draw_now_leaves_out_the_sleep_before_it() {
        const ASLEEP: u8 = 3;
        let mut v = draining(NOW - 60, &[(15, 50.0, 1.0, -60)]);
        v.iter_mut().for_each(|x| x.tag = ASLEEP);
        let mut woke = s(NOW, 50.0, false);
        woke.ma = -850;
        v.push(woke);
        let gauge = Gauge { full_mah: Some(5000), sleep_tag: Some(ASLEEP) };
        assert!(!matches!(estimate_full(&v, NOW, None, gauge), Some(Estimate::Left { .. })), "{:?}", estimate_full(&v, NOW, None, gauge));
        // Four minutes awake: the draw of those minutes alone.
        for m in 1..=4 {
            let mut x = s(NOW + m * 60, 50.0, false);
            x.ma = -850;
            v.push(x);
        }
        let Some(Estimate::Left { basis: Basis::Draw { ma }, .. }) = estimate_full(&v, NOW + 240, None, gauge) else { panic!() };
        assert_eq!(ma, 850);
    }

    /// Sol review 01.12.2026: one garbage reading doesn't make the average, and a gauge that stopped reporting a current
    /// isn't stood in for by its older readings.
    #[test]
    fn a_garbage_or_old_reading_is_no_draw_now() {
        let mut v = draining(NOW, &[(15, 60.0, 6.0, -300)]);
        let n = v.len();
        v[n - 7].ma = -99_000;
        let Some(Estimate::Left { basis: Basis::Draw { ma }, .. }) = estimate_full(&v, NOW, None, g(5000)) else { panic!() };
        assert_eq!(ma, 300);
        let v = draining(NOW, &[(30, 60.0, 6.0, -300), (10, 57.0, 6.0, 0)]);
        assert!(!matches!(estimate_full(&v, NOW, None, g(5000)), Some(Estimate::Left { basis: Basis::Draw { .. }, .. })));
    }

    /// A steady drain whose current agrees with its slope keeps the slope (the check only stops a stale one).
    #[test]
    fn a_steady_slope_with_a_steady_current_is_shown() {
        let v = draining(NOW, &[(60, 80.0, 20.0, -900)]);
        assert!(matches!(estimate(&v, NOW), Some(Estimate::Left { basis: Basis::Slope, .. })), "{:?}", estimate(&v, NOW));
        // A game that ended: the draw fell to a third, the slope's hours are too short now.
        let v = draining(NOW, &[(60, 80.0, 20.0, -900), (8, 60.0, 6.0, -300)]);
        assert_eq!(estimate(&v, NOW), Some(Estimate::Changed));
    }

    fn left(v: &[Sample]) -> (f32, u64, u64) {
        match estimate(v, v.last().unwrap().t) {
            Some(Estimate::Left { per_hour, secs, over, .. }) => (per_hour, secs, over),
            other => panic!("expected Left, got {other:?}"),
        }
    }

    #[test]
    fn steady_discharge() {
        // 20 points an hour for an hour, from 80 to 60: down to the switch-off (2 %, 5 % on the RG Rotate), about 2.9 h left.
        let v = curve(NOW, 60, 80.0, 20.0, false);
        let (rate, secs, over) = left(&v);
        assert!((rate - 20.0).abs() < 1.5, "{rate}");
        let want = (60 - crate::low_battery::limits().critical) as f32 / 20.0 * 3600.0;
        assert!((secs as f32 - want).abs() < 600.0, "{secs} vs {want}");
        assert_eq!(over, 3600);
        // 6 points an hour from 100 %: a long day.
        let v = curve(NOW, 60, 100.0, 6.0, false);
        let (rate, secs, _) = left(&v);
        assert!((rate - 6.0).abs() < 1.0, "{rate}");
        assert!((secs as f32 / 3600.0 - 15.7).abs() < 3.0, "{secs}");
    }

    #[test]
    fn the_whole_numbers_of_a_fuel_gauge_are_smoothed_out() {
        // 12 points an hour, but the gauge adds a point of noise every other minute.
        let v: Vec<Sample> = curve(NOW, 75, 90.0, 12.0, false)
            .into_iter()
            .enumerate()
            .map(|(i, mut x)| {
                if i % 2 == 1 {
                    x.capacity = (x.capacity + 1).min(100);
                }
                x
            })
            .collect();
        let (rate, secs, _) = left(&v);
        assert!((rate - 12.0).abs() < 2.5, "{rate}");
        assert!((secs as f32 / 3600.0 - 6.5).abs() < 1.5, "{secs}");
    }

    #[test]
    fn the_recent_drain_counts_more_than_the_old() {
        // An hour of menus at 10 points an hour, then half an hour of a heavy game at 30.
        let mut v = curve(NOW - 1800, 60, 90.0, 10.0, false);
        let from = v.last().unwrap().capacity as f32;
        v.extend(curve(NOW, 30, from, 30.0, false).into_iter().skip(1));
        let (rate, _, _) = left(&v);
        // A plain average over the 90 minutes would be 16.7; the newer half hour pulls the rate up, not all the way to 30.
        let plain = (v[0].capacity as f32 - v.last().unwrap().capacity as f32) / 1.5;
        assert!(rate > plain + 1.5 && rate < 30.0, "plain {plain}, weighted {rate}");
    }

    #[test]
    fn too_little_data_says_so() {
        // 10 minutes on battery: too short.
        let v = curve(NOW, 10, 80.0, 40.0, false);
        assert_eq!(estimate(&v, NOW), Some(Estimate::NotEnough { have: 600 }));
        // 30 minutes but the gauge did not move: no honest rate.
        let v: Vec<Sample> = (0..=30).map(|m| s(NOW - 1800 + m * 60, 80.0, false)).collect();
        assert!(matches!(estimate(&v, NOW), Some(Estimate::NotEnough { .. })));
        // A drop of one point in an hour is a rounding, not a rate.
        let v: Vec<Sample> = (0..=60).map(|m| s(NOW - 3600 + m * 60, if m < 30 { 80.0 } else { 79.0 }, false)).collect();
        assert!(matches!(estimate(&v, NOW), Some(Estimate::NotEnough { .. })));
        // The newest sample is old (pocket-ui wasn't running): nothing to say about now.
        let v = curve(NOW - 3600, 30, 80.0, 20.0, false);
        assert_eq!(estimate(&v, NOW), Some(Estimate::NotEnough { have: 0 }));
        // One sample, none.
        assert_eq!(estimate(&v[..1], NOW - 3600), Some(Estimate::NotEnough { have: 0 }));
        assert_eq!(estimate(&[], NOW), None);
        // Going up while "discharging" (a gauge catching up) is no drain.
        let v = curve(NOW, 40, 50.0, -10.0, false);
        assert!(matches!(estimate(&v, NOW), Some(Estimate::NotEnough { .. })), "{:?}", estimate(&v, NOW));
    }

    #[test]
    fn charging_gives_the_time_until_full() {
        // One point a minute: 60 % -> 100 % takes 40 more minutes.
        let v = curve(NOW, 20, 40.0, 60.0, true);
        let Some(Estimate::Charging { full_in: Some(secs), per_hour }) = estimate(&v, NOW) else {
            panic!("{:?}", estimate(&v, NOW))
        };
        assert!((per_hour - 60.0).abs() < 6.0, "{per_hour}");
        assert!((secs as f32 - 2400.0).abs() < 400.0, "{secs}");
        // Only just plugged in: no time yet, but it is known to be charging.
        let v = curve(NOW, 3, 40.0, 60.0, true);
        assert!(
            matches!(estimate(&v, NOW), Some(Estimate::Charging { full_in: None, .. })),
            "{:?}",
            estimate(&v, NOW)
        );
        // Full on the charger.
        let mut v = curve(NOW, 20, 90.0, 30.0, true);
        v.last_mut().unwrap().full = true;
        assert_eq!(estimate(&v, NOW), Some(Estimate::Full));
        // "Full" well below full: charging stopped early; plugged in, not full.
        let mut v = curve(NOW, 20, 58.0, 0.0, true);
        v.last_mut().unwrap().charging = false;
        v.last_mut().unwrap().full = true;
        assert_eq!(estimate(&v, NOW), Some(Estimate::PluggedIn));
    }

    #[test]
    fn plugging_in_starts_a_new_run() {
        let mut v = curve(NOW - 600, 60, 80.0, 20.0, false);
        v.extend(curve(NOW, 10, 62.0, 60.0, true).into_iter().skip(1));
        // 10 minutes of charging after an hour on battery: charging, and not "20 % an hour" mixed in.
        assert!(matches!(estimate(&v, NOW), Some(Estimate::Charging { .. })), "{:?}", estimate(&v, NOW));
        // Unplugged again for 5 minutes: not enough data, the earlier hour is another run.
        let mut w = v.clone();
        w.extend(curve(NOW + 300, 5, 72.0, 20.0, false).into_iter().skip(1));
        assert_eq!(estimate(&w, NOW + 300), Some(Estimate::NotEnough { have: 240 }));
    }

    #[test]
    fn a_jump_after_sleep_is_not_a_rate() {
        // 5 hours of play, 8 hours asleep (60 % -> 40 %), then the device wakes.
        let mut v = curve(NOW - 8 * 3600 - 3 * 60, 5 * 60, 90.0, 6.0, false);
        let before = v.last().unwrap().capacity;
        assert!((before as i32 - 60).abs() <= 1);
        // Just woke: three samples, no estimate and no jump of 20 points in it.
        v.extend(curve(NOW, 3, 40.0, 12.0, false));
        let got = estimate(&v, NOW);
        assert_eq!(got, Some(Estimate::NotEnough { have: 180 }), "only what happened since the wake counts");
        // Half an hour later: the rate of the half hour, 12 an hour, at 34 % = 2.8 h; not the jump.
        let mut w = v.clone();
        w.truncate(v.len() - 4);
        w.extend(curve(NOW + 1800, 30, 40.0, 12.0, false));
        let (rate, secs, over) = left(&w);
        assert!((rate - 12.0).abs() < 2.0, "{rate}");
        assert!((secs as f32 / 3600.0 - 34.0 / 12.0).abs() < 0.7, "{secs}");
        assert_eq!(over, 1800);
        // Charged while off: 30 % before, 80 % after. Same thing the other way round.
        let mut c = curve(NOW - 5 * 3600, 30, 45.0, 30.0, false);
        c.extend(curve(NOW, 40, 80.0, 12.0, false));
        let (rate, _, over) = left(&c);
        assert!((rate - 12.0).abs() < 2.0, "{rate}");
        assert_eq!(over, 2400);
    }

    #[test]
    fn a_jump_without_a_gap_starts_a_new_run_too() {
        // The gauge re-learns the battery: 25 minutes at 12 an hour, +9 points at once, 25 more minutes.
        let mut v = curve(NOW - 1500, 25, 70.0, 12.0, false);
        let top = v.last().unwrap().capacity as f32;
        v.extend(curve(NOW, 25, top + 9.0, 12.0, false).into_iter());
        let (rate, _, over) = left(&v);
        assert!((rate - 12.0).abs() < 2.0, "{rate}");
        assert_eq!(over, 1500);
    }

    fn history(parts: &[(&str, u64, f32, bool)]) -> (History, u64) {
        // (activity, minutes, points an hour, charging), one after the other, 10 min of sleep between none.
        let mut h = History::new();
        let mut t = NOW - 6 * 3600;
        let mut cap = 95.0f32;
        for (activity, minutes, rate, charging) in parts {
            for _ in 0..*minutes {
                let mut x = s(t, cap, *charging);
                x.ma = 1000;
                x.mv = 4000;
                h.push(x, if *activity == "-" { None } else { Some(activity) });
                t += 60;
                cap += if *charging { *rate / 60.0 } else { -*rate / 60.0 };
            }
        }
        (h, t)
    }

    #[test]
    fn each_system_gets_its_own_rate_and_watts() {
        let (h, now) = history(&[("-", 40, 6.0, false), ("ps2", 90, 18.0, false), ("gba", 60, 5.0, false), ("-", 10, 6.0, true)]);
        let d = draws(&h, now);
        let get = |t: Option<&str>| d.iter().find(|x| x.tag.as_deref() == t).unwrap_or_else(|| panic!("{t:?} in {d:?}"));
        assert!((get(Some("ps2")).per_hour - 18.0).abs() < 2.0, "{d:?}");
        assert!((get(Some("gba")).per_hour - 5.0).abs() < 1.5, "{d:?}");
        assert!((get(None).per_hour - 6.0).abs() < 2.0, "{d:?}");
        assert_eq!(get(Some("ps2")).minutes, 89);
        assert!((get(Some("ps2")).watts.unwrap() - 4.0).abs() < 0.01);
        // The one that ran longest first.
        assert_eq!(d[0].tag.as_deref(), Some("ps2"));
    }

    #[test]
    fn a_game_played_for_five_minutes_has_no_rate_yet() {
        let (h, now) = history(&[("-", 60, 6.0, false), ("n64", 5, 30.0, false)]);
        let d = draws(&h, now);
        assert!(d.iter().all(|x| x.tag.as_deref() != Some("n64")), "{d:?}");
        assert!(d.iter().any(|x| x.tag.is_none()));
    }

    #[test]
    fn charging_and_sleeping_do_not_count_as_a_system_using_power() {
        let (mut h, now) = history(&[("ps2", 30, 30.0, false)]);
        // Slept for 5 hours with the game paused, 30 points lost.
        for m in 0..30u64 {
            let mut x = s(now + 5 * 3600 + m * 60, 65.0 - m as f32 * 0.5, false);
            x.ma = 1000;
            h.push(x, Some("ps2"));
        }
        // Then plugged in during the game.
        for m in 0..30u64 {
            h.push(s(now + 6 * 3600 + m * 60, 50.0 + m as f32, true), Some("ps2"));
        }
        let end = now + 6 * 3600 + 30 * 60;
        let d = draws(&h, end);
        let ps2 = d.iter().find(|x| x.tag.as_deref() == Some("ps2")).unwrap();
        assert_eq!(ps2.minutes, 29 + 29, "{d:?}: only minutes on battery, none across the sleep");
        assert!(ps2.per_hour < 32.0, "{ps2:?}");
    }
}
