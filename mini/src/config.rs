//! What a handheld may need changed without a new build: the framebuffer's mode, the panel's turn and visible columns,
//! the key codes, the input devices, how a game is handed over. All of it from environment variables, which the app's
//! `launch.sh` sets from `Apps/pocket-ui mini.pak/config.sh` (`config-example.sh` copied there, never shipped, so a new version
//! unzipped on top keeps it; edit over SSH, start the app again, done). Every value is written to the log at
//! start, with where it came from.
//!
//!   POCKET_MINI_FB=/dev/fb0             the framebuffer
//!   POCKET_MINI_INPUT=/dev/input/event0 the button devices, comma separated ("all": every /dev/input/event*)
//!   POCKET_MINI_ROTATE=180              180 (the Mini family's panels are mounted upside down) or 0
//!   POCKET_MINI_X=auto, POCKET_MINI_Y=auto  where the 750 x 560 picture sits on the screen (screen pixels, after the
//!                                       turn); auto: left/top edge (a 752-wide mode leaves 2 columns on the right)
//!   POCKET_MINI_PAGES=auto              pages to flip between (1 writes straight into the shown page)
//!   POCKET_MINI_ORDER=auto              pixel byte order: auto (from the framebuffer's bitfields), bgra or rgba
//!   POCKET_MINI_KEYS=A=57,B=29,...      key codes that differ from the Miyoo table (input.rs)
//!   POCKET_MINI_MENU=release            MENU acts when let go alone (Allium's MENU+arrows stay volume/brightness);
//!                                       "press": at once
//!   POCKET_MINI_HANDOVER=auto           auto: Allium's game info for games Allium's index knows, the bare emulator for
//!                                       the others (see launch.rs); "allium": always game info; "bare": never
//!   POCKET_MINI_DRY=0                   1: a game is not started, only its game info written to the log
//!   POCKET_MINI_SCENE_MS=16             the insert scene's frame period (60 FPS default; 33 for 30 FPS)
//!   POCKET_MINI_VSYNC=auto              auto: page flips on the panel's vertical blank: on the Mini's "MStar FB0" the
//!                                       pan alone (it waits for the blank itself), elsewhere the pan and then
//!                                       FBIO_WAITFORVSYNC when the panel offers it; 1: as auto but always on;
//!                                       pan, after (pan then wait), before (wait then pan): that order; 0: never wait
//!   POCKET_MINI_FRAMES=1                a line of paint/present times every 30 painted frames in the log
//!   POCKET_MINI_TRACE=0                 1: every button event in the log

use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Auto,
    Bgra,
    Rgba,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handover {
    Auto,
    Allium,
    Bare,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub fb: String,
    pub inputs: Vec<String>,
    pub rotate180: bool,
    pub x: Option<u32>,
    pub y: Option<u32>,
    pub pages: Option<u32>,
    pub order: Order,
    pub keys: Vec<(u16, crate::input::Key)>,
    pub menu_on_release: bool,
    pub handover: Handover,
    pub dry: bool,
    pub scene_ms: u64,
    /// `None`: auto (fb.rs `vsync_choice`); `Some(mode)`: that flip.
    pub vsync: Option<crate::fb::Vsync>,
    /// `POCKET_MINI_VSYNC=1`: auto, but never without the blank.
    pub vsync_on: bool,
    pub frames: bool,
    pub trace: bool,
    /// The file launch.sh counts unfinished starts in; removed once this start is good (main.rs).
    pub starts_file: Option<PathBuf>,
    /// launch.sh's copy of alliumd's stdout (allium.log): a game gets it back, so RetroArch's log stays out of ours.
    pub orig_fd: Option<i32>,
    /// What was set and how it was read, for the log.
    pub notes: Vec<String>,
}

fn flag(v: &str) -> bool {
    matches!(v.trim(), "1" | "yes" | "true" | "on")
}

impl Config {
    pub fn from_env() -> Self {
        Self::from(|k| std::env::var(k).ok())
    }

    /// The configuration from a lookup (the environment; a map in the tests). A value that does not parse keeps the
    /// default and says so in `notes`.
    pub fn from(get: impl Fn(&str) -> Option<String>) -> Self {
        let mut notes = Vec::new();
        let mut c = Config {
            fb: "/dev/fb0".into(),
            inputs: vec!["/dev/input/event0".into()],
            rotate180: true,
            x: None,
            y: None,
            pages: None,
            order: Order::Auto,
            keys: Vec::new(),
            menu_on_release: true,
            handover: Handover::Auto,
            dry: false,
            scene_ms: 16,
            vsync: None,
            vsync_on: false,
            frames: true,
            trace: false,
            starts_file: None,
            orig_fd: None,
            notes: Vec::new(),
        };
        let mut bad = |k: &str, v: &str| notes.push(format!("{k}={v:?} not understood, default kept"));
        if let Some(v) = get("POCKET_MINI_FB") {
            c.fb = v;
        }
        if let Some(v) = get("POCKET_MINI_INPUT") {
            c.inputs = if v.trim() == "all" { all_event_devices() } else { v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect() };
        }
        if let Some(v) = get("POCKET_MINI_ROTATE") {
            match v.trim() {
                "180" => c.rotate180 = true,
                "0" => c.rotate180 = false,
                _ => bad("POCKET_MINI_ROTATE", &v),
            }
        }
        for (k, slot) in [("POCKET_MINI_X", &mut c.x), ("POCKET_MINI_Y", &mut c.y), ("POCKET_MINI_PAGES", &mut c.pages)] {
            if let Some(v) = get(k) {
                match v.trim() {
                    "auto" | "" => {}
                    n => match n.parse() {
                        Ok(n) => *slot = Some(n),
                        Err(_) => bad(k, &v),
                    },
                }
            }
        }
        if let Some(v) = get("POCKET_MINI_ORDER") {
            match v.trim() {
                "auto" => {}
                "bgra" => c.order = Order::Bgra,
                "rgba" => c.order = Order::Rgba,
                _ => bad("POCKET_MINI_ORDER", &v),
            }
        }
        if let Some(v) = get("POCKET_MINI_KEYS") {
            for pair in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                let parsed = pair.split_once('=').and_then(|(name, code)| Some((crate::input::key_named(name.trim())?, code.trim().parse::<u16>().ok()?)));
                match parsed {
                    Some((key, code)) => c.keys.push((code, key)),
                    None => bad("POCKET_MINI_KEYS", pair),
                }
            }
        }
        if let Some(v) = get("POCKET_MINI_MENU") {
            match v.trim() {
                "release" => c.menu_on_release = true,
                "press" => c.menu_on_release = false,
                _ => bad("POCKET_MINI_MENU", &v),
            }
        }
        if let Some(v) = get("POCKET_MINI_HANDOVER") {
            match v.trim() {
                "auto" => c.handover = Handover::Auto,
                "allium" => c.handover = Handover::Allium,
                "bare" => c.handover = Handover::Bare,
                _ => bad("POCKET_MINI_HANDOVER", &v),
            }
        }
        if let Some(v) = get("POCKET_MINI_DRY") {
            c.dry = flag(&v);
        }
        if let Some(v) = get("POCKET_MINI_SCENE_MS") {
            match v.trim().parse() {
                Ok(n) => c.scene_ms = n,
                Err(_) => bad("POCKET_MINI_SCENE_MS", &v),
            }
        }
        if let Some(v) = get("POCKET_MINI_VSYNC") {
            match v.trim() {
                "auto" | "" => c.vsync = None,
                "0" | "no" | "false" | "off" => c.vsync = Some(crate::fb::Vsync::Off),
                "pan" => c.vsync = Some(crate::fb::Vsync::Pan),
                "after" => c.vsync = Some(crate::fb::Vsync::After),
                "before" => c.vsync = Some(crate::fb::Vsync::Before),
                t if flag(t) => {
                    c.vsync = None;
                    c.vsync_on = true;
                }
                _ => bad("POCKET_MINI_VSYNC", &v),
            }
        }
        if let Some(v) = get("POCKET_MINI_FRAMES") {
            c.frames = flag(&v);
        }
        if let Some(v) = get("POCKET_MINI_TRACE") {
            c.trace = flag(&v);
        }
        c.starts_file = get("POCKET_MINI_STARTS_FILE").filter(|s| !s.is_empty()).map(PathBuf::from);
        c.orig_fd = get("POCKET_MINI_ORIG_FD").and_then(|v| v.trim().parse().ok());
        c.notes = notes;
        c
    }

    /// One line per setting, for the log.
    pub fn describe(&self) -> String {
        let at = |v: Option<u32>| v.map_or("auto".to_string(), |n| n.to_string());
        let mut s = format!(
            "config: fb={} input={} rotate={} x={} y={} pages={} order={:?} menu={} handover={:?} dry={} scene_ms={} vsync={} frames={} trace={}",
            self.fb,
            self.inputs.join(","),
            if self.rotate180 { 180 } else { 0 },
            at(self.x),
            at(self.y),
            at(self.pages),
            self.order,
            if self.menu_on_release { "release" } else { "press" },
            self.handover,
            self.dry,
            self.scene_ms,
            self.vsync.map_or(if self.vsync_on { "1" } else { "auto" }, |v| v.word()),
            self.frames,
            self.trace,
        );
        if !self.keys.is_empty() {
            s += &format!(" keys={:?}", self.keys);
        }
        for n in &self.notes {
            s += &format!("\nconfig: {n}");
        }
        s
    }
}

/// Every `/dev/input/event*`, in number order.
pub fn all_event_devices() -> Vec<String> {
    let mut v: Vec<(u32, String)> = std::fs::read_dir("/dev/input")
        .map(|d| {
            d.flatten()
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let n = name.strip_prefix("event")?.parse().ok()?;
                    Some((n, e.path().display().to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Key;

    fn with(pairs: &[(&str, &str)]) -> Config {
        let m: std::collections::HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::from(|k| m.get(k).cloned())
    }

    #[test]
    fn nothing_set_is_the_miyoo_default() {
        let c = with(&[]);
        assert_eq!(c.fb, "/dev/fb0");
        assert_eq!(c.inputs, vec!["/dev/input/event0".to_string()]);
        assert!(c.rotate180 && c.menu_on_release && !c.dry);
        assert_eq!((c.x, c.y, c.pages, c.order, c.handover), (None, None, None, Order::Auto, Handover::Auto));
        assert_eq!(c.vsync, None, "vsync: auto (on when the panel offers it)");
        assert_eq!(c.scene_ms, 16, "insert scene defaults to 60 FPS (16 ms)");
        assert!(c.notes.is_empty());
    }

    #[test]
    fn every_setting_is_read_and_a_typo_keeps_the_default_and_is_logged() {
        let c = with(&[
            ("POCKET_MINI_ROTATE", "0"),
            ("POCKET_MINI_X", "2"),
            ("POCKET_MINI_PAGES", "1"),
            ("POCKET_MINI_ORDER", "rgba"),
            ("POCKET_MINI_KEYS", "A=30, b=48,Menu=1,Q=7"),
            ("POCKET_MINI_MENU", "press"),
            ("POCKET_MINI_HANDOVER", "bare"),
            ("POCKET_MINI_DRY", "1"),
            ("POCKET_MINI_INPUT", "/dev/input/event0,/dev/input/event1"),
            ("POCKET_MINI_Y", "zwei"),
        ]);
        assert!(!c.rotate180);
        assert_eq!((c.x, c.y, c.pages, c.order), (Some(2), None, Some(1), Order::Rgba));
        assert_eq!(c.keys, vec![(30, Key::A), (48, Key::B), (1, Key::Menu)]);
        assert!(!c.menu_on_release && c.dry);
        assert_eq!(c.handover, Handover::Bare);
        assert_eq!(c.inputs.len(), 2);
        assert_eq!(c.notes.len(), 2, "{:?}", c.notes);
        assert!(c.describe().contains("POCKET_MINI_Y"));
    }

    #[test]
    fn vsync_reads_auto_on_off_and_the_three_orders() {
        use crate::fb::Vsync;
        assert_eq!(with(&[("POCKET_MINI_VSYNC", "auto")]).vsync, None);
        let on = with(&[("POCKET_MINI_VSYNC", "1")]);
        assert_eq!((on.vsync, on.vsync_on), (None, true));
        assert_eq!(with(&[("POCKET_MINI_VSYNC", "0")]).vsync, Some(Vsync::Off));
        assert_eq!(with(&[("POCKET_MINI_VSYNC", "pan")]).vsync, Some(Vsync::Pan));
        assert_eq!(with(&[("POCKET_MINI_VSYNC", "after")]).vsync, Some(Vsync::After));
        assert_eq!(with(&[("POCKET_MINI_VSYNC", "before")]).vsync, Some(Vsync::Before));
        let c = with(&[("POCKET_MINI_VSYNC", "maybe")]);
        assert_eq!((c.vsync, c.notes.len()), (None, 1));
    }
}
