//! The hardware clock (RTC) of this handheld, found the one way for every user of it: the wake alarm of switching off
//! after sleeping (`auto_off::Rtc`), whether the clock survives a power off (`clock_check`), and the clock set by hand
//! (`manual_time::write_rtc` through `system_ctl`).
//!
//! Most handhelds expose their RTC as `rtc0`. The Allwinner H700 ones (ROCKNIX's H700 image, the RG35XX Plus read
//! back) expose only `rtc1` (`sun6i-rtc`), with no `rtc0`, no `/dev/rtc0` and no `/proc/driver/rtc`. A fixed `rtc0`
//! path there armed no wake alarm at all: the Pocket never woke to switch off after sleeping and stayed asleep until
//! someone opened it, the time long past.

use std::path::{Path, PathBuf};

/// Where the kernel lists its RTCs.
pub const SYSFS: &str = "/sys/class/rtc";
/// The name used when no RTC is listed: what every path said before (the virtual device, a test host).
pub const FALLBACK: &str = "rtc0";

/// The RTCs under `sys` (`rtc0`, `rtc1`, ...), in number order (`rtc2` before `rtc10`).
fn listed(sys: &Path) -> Vec<String> {
    let mut names: Vec<(u32, String)> = std::fs::read_dir(sys)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let n = name.strip_prefix("rtc")?.parse::<u32>().ok()?;
            Some((n, name))
        })
        .collect();
    names.sort();
    names.into_iter().map(|(_, name)| name).collect()
}

/// The RTC's device may wake the system (`device/power/wakeup`): "enabled", "disabled", or None when the file is missing.
pub fn wakeup(sys: &Path, name: &str) -> Option<String> {
    let text = std::fs::read_to_string(sys.join(name).join("device/power/wakeup")).ok()?;
    Some(text.trim().to_string()).filter(|t| !t.is_empty())
}

/// The RTCs with a `wakealarm` file (the kernel adds it only to an RTC that can set an alarm and may wake the system),
/// in number order.
fn with_alarm(sys: &Path) -> Vec<String> {
    listed(sys).into_iter().filter(|n| sys.join(n).join("wakealarm").exists()).collect()
}

/// The RTC for wake alarms: the lowest numbered one with a `wakealarm` file whose wakeup is not switched off
/// (`device/power/wakeup` "disabled": its alarm would never wake a suspend). None: no RTC here can wake the system.
pub fn for_alarm(sys: &Path) -> Option<String> {
    with_alarm(sys).into_iter().find(|n| wakeup(sys, n).as_deref() != Some("disabled"))
}

/// The RTC that keeps the time across a power off: the one the kernel read the clock from at this boot (`hctosys` 1),
/// else the lowest numbered one. None: there is no RTC.
pub fn for_time(sys: &Path) -> Option<String> {
    let names = listed(sys);
    let read_at_boot = names
        .iter()
        .find(|n| std::fs::read_to_string(sys.join(n).join("hctosys")).is_ok_and(|t| t.trim() == "1"));
    read_at_boot.or(names.first()).cloned()
}

/// The time the hardware clock kept, where the system starts without reading it: PaperPlaneOS looks for `rtc0`, and the
/// H700 has only `rtc1`. Some only when the system's clock (`now`) is from before this build and the kept time is not.
pub fn kept_time(sys: &Path, now: i64, built: i64) -> Option<i64> {
    if !crate::clock_check::looks_wrong(now, built) {
        return None;
    }
    let kept = std::fs::read_to_string(sys.join(for_time(sys)?).join("since_epoch")).ok()?.trim().parse().ok()?;
    (!crate::clock_check::looks_wrong(kept, built)).then_some(kept)
}

/// The `wakealarm` file, and whether an alarm there can wake the system. The RTC `for_alarm` finds (true); else one whose
/// wakeup is switched off (false: never armed, as no wake would come, but still cleared before a power off and read
/// back in the logs); else `rtc0`'s path (false; it does not exist, and the logs say so).
pub fn alarm_file(sys: &Path) -> (PathBuf, bool) {
    if let Some(name) = for_alarm(sys) {
        return (sys.join(name).join("wakealarm"), true);
    }
    let name = with_alarm(sys).into_iter().next().unwrap_or_else(|| FALLBACK.into());
    (sys.join(name).join("wakealarm"), false)
}

/// A reading from the alarm device, without converting its epoch to the system clock.
#[derive(Clone, Debug)]
pub(crate) struct Reading {
    pub name: String,
    pub since_epoch: Option<u64>,
    pub wakealarm: String,
}

impl Reading {
    pub fn delta(&self, before: &Self) -> Option<u64> {
        (self.name == before.name).then_some(())?;
        self.since_epoch?.checked_sub(before.since_epoch?)
    }

    /// The kernel reports an absolute second after a relative write. Allow for a tick during readback.
    pub fn armed_for(&self, seconds: u64) -> Option<u64> {
        let target = self.wakealarm.parse::<u64>().ok()?;
        let left = target.checked_sub(self.since_epoch?)?;
        (left > 0 && left.abs_diff(seconds) <= 1).then_some(target)
    }

    /// Only a still-armed, matching alarm that expired near this wake can corroborate missing sleep.
    pub fn expired(&self, before: &Self, target: u64) -> bool {
        before.wakealarm.parse::<u64>() == Ok(target)
            && before.since_epoch.is_some_and(|t| t < target)
            && self.wakealarm == "none"
            && self.since_epoch.is_some_and(|t| t >= target && t - target <= 5)
    }
}

/// The device node of the RTC that keeps the time (`for_time`), under `dev` (`/dev`).
pub fn time_device(sys: &Path, dev: &Path) -> PathBuf {
    dev.join(for_time(sys).unwrap_or_else(|| FALLBACK.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn rtc(sys: &Path, name: &str, alarm: bool, wakeup: Option<&str>) {
        let dir = sys.join(name);
        std::fs::create_dir_all(dir.join("device/power")).unwrap();
        std::fs::write(dir.join("since_epoch"), "1793051500\n").unwrap();
        if alarm {
            std::fs::write(dir.join("wakealarm"), "").unwrap();
        }
        if let Some(w) = wakeup {
            std::fs::write(dir.join("device/power/wakeup"), format!("{w}\n")).unwrap();
        }
    }

    /// The Allwinner H700 handhelds list only `rtc1` (`sun6i-rtc`): the wake alarm, the clock check and the clock set by
    /// hand must all find it, not a `rtc0` that isn't there.
    #[test]
    fn an_h700_with_only_rtc1_is_found_for_the_alarm_and_the_time() {
        let d = TestDir::new("rtc-h700");
        let sys = d.join("sys/class/rtc");
        rtc(&sys, "rtc1", true, Some("enabled"));
        assert_eq!(for_alarm(&sys).as_deref(), Some("rtc1"));
        assert_eq!(alarm_file(&sys), (sys.join("rtc1/wakealarm"), true));
        assert_eq!(for_time(&sys).as_deref(), Some("rtc1"));
        assert_eq!(time_device(&sys, &d.join("dev")), d.join("dev/rtc1"));
        assert_eq!(wakeup(&sys, "rtc1").as_deref(), Some("enabled"));
    }

    #[test]
    fn rtc0_wins_where_it_is_there_and_numbers_sort_as_numbers() {
        let d = TestDir::new("rtc-order");
        let sys = d.join("sys/class/rtc");
        for name in ["rtc10", "rtc2", "rtc0"] {
            rtc(&sys, name, true, Some("enabled"));
        }
        assert_eq!(for_alarm(&sys).as_deref(), Some("rtc0"));
        assert_eq!(for_time(&sys).as_deref(), Some("rtc0"));
        std::fs::remove_dir_all(sys.join("rtc0")).unwrap();
        assert_eq!(for_alarm(&sys).as_deref(), Some("rtc2"), "rtc2 before rtc10");
        assert_eq!(for_time(&sys).as_deref(), Some("rtc2"));
    }

    #[test]
    fn the_alarm_goes_to_an_rtc_that_can_wake_and_the_time_to_the_one_read_at_boot() {
        let d = TestDir::new("rtc-wake");
        let sys = d.join("sys/class/rtc");
        // rtc0 keeps the time but has no alarm (a PMIC's clock without an interrupt); rtc1 has its wakeup switched off;
        // rtc2 can wake.
        rtc(&sys, "rtc0", false, None);
        rtc(&sys, "rtc1", true, Some("disabled"));
        rtc(&sys, "rtc2", true, Some("enabled"));
        assert_eq!(for_alarm(&sys).as_deref(), Some("rtc2"));
        std::fs::write(sys.join("rtc2/device/power/wakeup"), "disabled\n").unwrap();
        assert_eq!(for_alarm(&sys), None, "an RTC whose wakeup is off never counts as one that wakes");
        assert_eq!(alarm_file(&sys), (sys.join("rtc1/wakealarm"), false), "kept for the disarm, never armed");
        assert_eq!(for_time(&sys).as_deref(), Some("rtc0"));
        std::fs::write(sys.join("rtc2/hctosys"), "1\n").unwrap();
        std::fs::write(sys.join("rtc0/hctosys"), "0\n").unwrap();
        assert_eq!(for_time(&sys).as_deref(), Some("rtc2"), "the one the kernel set the clock from");
    }

    /// An H700 on PaperPlaneOS without Wi-Fi: every start is in 1970, and the time set by hand lives on in rtc1.
    #[test]
    fn a_start_in_1970_goes_on_from_the_time_the_hardware_clock_kept() {
        let d = TestDir::new("rtc-kept");
        let sys = d.join("sys/class/rtc");
        let (built, set) = (1_793_000_000, 1_793_019_900);
        assert_eq!(kept_time(&sys, 60, built), None, "no hardware clock");
        rtc(&sys, "rtc1", true, None);
        let keeps = |t: i64| std::fs::write(sys.join("rtc1/since_epoch"), format!("{t}\n")).unwrap();
        keeps(637_513);
        assert_eq!(kept_time(&sys, 60, built), None, "it was never set either");
        keeps(set);
        assert_eq!(kept_time(&sys, 60, built), Some(set));
        assert_eq!(kept_time(&sys, set + 500, built), None, "a clock that is right is left alone");
    }

    #[test]
    fn no_rtc_falls_back_to_the_old_rtc0_paths() {
        let d = TestDir::new("rtc-none");
        let sys = d.join("sys/class/rtc");
        assert_eq!(for_alarm(&sys), None);
        assert_eq!(for_time(&sys), None);
        assert_eq!(alarm_file(&sys), (sys.join("rtc0/wakealarm"), false));
        assert_eq!(time_device(&sys, Path::new("/dev")), Path::new("/dev/rtc0"));
        // Other entries in the folder are no RTCs.
        std::fs::create_dir_all(sys.join("rtc")).unwrap();
        std::fs::create_dir_all(sys.join("rtcx1")).unwrap();
        assert_eq!(for_time(&sys), None);
    }
}
