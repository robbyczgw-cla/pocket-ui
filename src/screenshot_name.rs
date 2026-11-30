//! The screenshots' folder and file names (`screenshot.rs` writes them on Linux, Android's player in its own folder, the
//! gallery reads them): `<dir>/<system>/<game> <YYYY-MM-DD HH-MM-SS>.png`. Pure names and the clock, so both module sets
//! (`linux_modules`, `android_modules`) have it.

use std::path::{Path, PathBuf};

/// The folder on the device.
pub const DEFAULT_DIR: &str = "/storage/roms/screenshots";

/// The longest game part of a file name, in bytes; with the time and ".png" it stays far under the 255 of the card.
pub(crate) const NAME_MAX: usize = 120;

/// The screenshots folder (`POCKETUI_SCREENSHOTS` overrides it).
pub fn dir() -> PathBuf {
    std::env::var_os("POCKETUI_SCREENSHOTS").filter(|d| !d.is_empty()).map_or_else(|| PathBuf::from(DEFAULT_DIR), PathBuf::from)
}

/// A name as one safe path part: no slash or backslash (a game called "AC/DC" must not make a folder), none of the
/// characters vfat/exFAT refuse (`: * ? " < > |`), no control characters, no leading dot (it would hide the file), no
/// trailing dot or space, at most [`NAME_MAX`] bytes. Everything refused becomes an underscore; nothing left becomes
/// "game". Unicode stays as it is.
pub fn clean(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    if out.starts_with('.') {
        out.replace_range(..1, "_");
    }
    while out.len() > NAME_MAX {
        out.pop();
    }
    let kept = out.trim_end_matches(['.', ' ']).len();
    out.truncate(kept);
    let kept = out.trim_start().len();
    out.drain(..out.len() - kept);
    if out.is_empty() {
        "game".into()
    } else {
        out
    }
}

/// A local date and time, to the second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub min: u32,
    pub sec: u32,
}

impl Stamp {
    /// Now, in the device's time zone.
    pub fn now() -> Stamp {
        // SAFETY: time(NULL) only reads the clock.
        Stamp::at(unsafe { libc::time(std::ptr::null_mut()) } as i64)
    }

    /// A Unix time in the device's time zone (the report's file name, `report::file_name`).
    pub fn at(unix: i64) -> Stamp {
        let t = unix as libc::time_t;
        // SAFETY: localtime_r only writes into the struct handed in.
        let tm = unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            tm
        };
        if t <= 0 {
            return Stamp { year: 1970, month: 1, day: 1, hour: 0, min: 0, sec: 0 };
        }
        Stamp { year: tm.tm_year + 1900, month: (tm.tm_mon + 1) as u32, day: tm.tm_mday as u32, hour: tm.tm_hour as u32, min: tm.tm_min as u32, sec: tm.tm_sec as u32 }
    }

    /// "2026-10-24 18-05-09": dashes in the time, because the card refuses a colon in a name.
    pub fn text(&self) -> String {
        format!("{:04}-{:02}-{:02} {:02}-{:02}-{:02}", self.year, self.month, self.day, self.hour, self.min, self.sec)
    }
}

/// The file name of a screenshot: `<game> <stamp>.png`; `n` > 1 adds " (n)" for a second one in the same second.
pub fn file_name(game: &str, stamp: &Stamp, n: u32) -> String {
    let more = if n > 1 { format!(" ({n})") } else { String::new() };
    format!("{} {}{more}.png", clean(game), stamp.text())
}

/// Where a screenshot goes: `<dir>/<system>/<game> <stamp>.png`; if that name is taken (two presses in one second),
/// the first free ` (2)`, ` (3)` ....
pub fn target(dir: &Path, system: &str, game: &str, stamp: &Stamp) -> PathBuf {
    let folder = dir.join(clean(system));
    let mut path = folder.join(file_name(game, stamp, 1));
    let mut n = 1;
    while path.symlink_metadata().is_ok() && n < 999 {
        n += 1;
        path = folder.join(file_name(game, stamp, n));
    }
    path
}

