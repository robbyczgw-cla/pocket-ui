//! A new handheld's questions, answered by the binary itself over SSH:
//!
//!   pocket-mini probe            what the device is: model, the framebuffer's mode, the input devices, the lid,
//!                                Allium's version and tables, the card's games, memory; also written to the log at start
//!   pocket-mini pattern [S]      a test picture for S seconds (default 20): which screen columns and rows show, which
//!                                way up, which colour order; and where the 750 x 560 picture would sit
//!   pocket-mini keys [S]         every button event of every input device for S seconds (default 20), with the button
//!                                it means here
//!   pocket-mini plan [--all]     how the first game of every system (every game: --all) would start: core, command,
//!                                hand-over or bare; starts nothing
//!
//! `pattern` and `keys` want the launcher stopped meanwhile (the tools send it SIGSTOP and SIGCONT; it repaints then).

use std::path::Path;
use std::time::{Duration, Instant};

use pocket_ui::gfx::Canvas;
use pocket_ui::text::{Face, Text};

use crate::config::Config;
use crate::fb::{Framebuffer, Setup};

pub fn setup(cfg: &Config) -> Setup {
    Setup {
        rotate180: cfg.rotate180,
        x: cfg.x,
        y: cfg.y,
        pages: cfg.pages,
        rgba: match cfg.order {
            crate::config::Order::Auto => None,
            crate::config::Order::Rgba => Some(true),
            crate::config::Order::Bgra => Some(false),
        },
    }
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn model_from(hall_sensor: &Path, event1: &Path, axp_test: &Path) -> &'static str {
    if hall_sensor.exists() || event1.exists() {
        "MY285 Miyoo Mini Flip"
    } else if axp_test.exists() {
        "MY354 Miyoo Mini+"
    } else {
        "MY283 Miyoo Mini (or not a Miyoo)"
    }
}

/// The model as Allium and OnionOS tell them apart (crates/common/src/platform/miyoo/mod.rs).
pub fn model() -> &'static str {
    model_from(
        Path::new("/sys/devices/soc0/soc/soc:hall-mh248/hallvalue"),
        Path::new("/dev/input/event1"),
        Path::new("/customer/app/axp_test"),
    )
}

/// Every input device with its name.
pub fn inputs() -> Vec<String> {
    crate::config::all_event_devices()
        .into_iter()
        .map(|p| {
            let n = p.trim_start_matches("/dev/input/");
            let name = read(&format!("/sys/class/input/{n}/device/name")).unwrap_or_else(|| "?".into());
            format!("{p} {name:?}")
        })
        .collect()
}

/// What the device says about itself, one fact per line (the log at start and `probe`).
pub fn device_lines() -> Vec<String> {
    let mut v = vec![format!("model: {}", model())];
    if let Some(t) = read("/proc/mi_modules/fb/mi_fb0") {
        for l in t.lines().filter(|l| l.contains("Timing") || l.contains("GUI_SHOW") || l.contains("Width")) {
            v.push(format!("mi_fb0: {}", l.trim()));
        }
    } else {
        v.push("mi_fb0: not readable".into());
    }
    for f in ["name", "virtual_size", "stride", "bits_per_pixel", "pan", "rotate", "modes", "mode"] {
        if let Some(t) = read(&format!("/sys/class/graphics/fb0/{f}")) {
            v.push(format!("sysfs fb0/{f}: {}", t.replace('\n', " | ")));
        }
    }
    v.extend(inputs().into_iter().map(|i| format!("input: {i}")));
    v.push(format!("lid hallvalue: {}", read("/sys/devices/soc0/soc/soc:hall-mh248/hallvalue").unwrap_or_else(|| "none".into())));
    if let Some(m) = read("/proc/meminfo") {
        let pick: Vec<&str> = m.lines().filter(|l| l.starts_with("MemTotal") || l.starts_with("MemAvailable") || l.starts_with("SwapTotal")).collect();
        v.push(format!("memory: {}", pick.join(", ").split_whitespace().collect::<Vec<_>>().join(" ")));
    }
    if let Some(c) = read("/proc/cpuinfo") {
        let n = c.lines().filter(|l| l.starts_with("processor")).count();
        let hw = c.lines().find(|l| l.starts_with("Hardware")).unwrap_or("").to_string();
        v.push(format!("cpu: {n} cores {hw}"));
    }
    if let Some(b) = read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq") {
        v.push(format!("cpu0 kHz: {b} (governor {})", read("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor").unwrap_or_default()));
    }
    v
}

pub fn probe(cfg: &Config, sd: &Path) {
    println!("pocket-mini {} ({})", env!("CARGO_PKG_VERSION"), option_env!("POCKET_MINI_COMMIT").unwrap_or("dev"));
    for l in device_lines() {
        println!("{l}");
    }
    match Framebuffer::open(&cfg.fb, setup(cfg)) {
        Ok(fb) => println!("{}", fb.info()),
        Err(e) => println!("fb: {}: {e}", cfg.fb),
    }
    println!("{}", cfg.describe());
    let allium = crate::launch::Allium::new(sd);
    println!("{}", allium.read_index());
    println!("{}", allium.describe());
    let systems = crate::library::scan(&sd.join("Roms"));
    let games: usize = systems.iter().map(|s| s.games.len()).sum();
    println!("card {}: {} systems, {games} games: {}", sd.display(), systems.len(), systems.iter().map(|s| format!("{} {}", s.name, s.games.len())).collect::<Vec<_>>().join(", "));
    println!("{}", crate::launch::launcher_state(&allium.base));
}

/// How the games would start, without starting one.
pub fn plan(cfg: &Config, sd: &Path, all: bool) {
    let allium = crate::launch::Allium::new(sd);
    println!("{}", allium.read_index());
    println!("{}", allium.describe());
    for s in crate::library::scan(&sd.join("Roms")) {
        for g in s.games.iter().take(if all { usize::MAX } else { 1 }) {
            match allium.game_info(&g.name, &g.path, None, &crate::launch::now_rfc3339()) {
                Some(info) => {
                    let way = allium.way(&info, cfg.handover);
                    println!("{} | {} | core {} | {} {:?} | swap {} | {:?}", s.name, g.path.display(), info.core, info.command, info.args, info.needs_swap, way);
                }
                None => println!("{} | {} | NO CORE in Allium's consoles.toml/cores.toml", s.name, g.path.display()),
            }
        }
    }
}

/// The test picture on the whole screen: the outermost three columns and rows in red, green, blue (so a photo tells
/// which of them the panel shows), "TOP" and "LEFT" where they should be, colour bars named, the 750 x 560 picture's
/// place framed in yellow, and the mode written in the middle.
pub fn pattern(cfg: &Config, secs: u64) -> Result<(), String> {
    let mut fb = Framebuffer::open(&cfg.fb, setup(cfg)).map_err(|e| format!("{}: {e}", cfg.fb))?;
    let (sw, sh) = fb.size();
    let mut buf = vec![0x202020u32; (sw * sh) as usize];
    let mut text = Text::retro_only();
    {
        let mut c = Canvas::new(&mut buf, sw, sh);
        let (w, h) = (sw as i32, sh as i32);
        let rgb = [0xff0000, 0x00ff00, 0x0000ff];
        for (i, col) in rgb.iter().enumerate() {
            let i = i as i32;
            c.rect(i, 0, 1, h, *col);
            c.rect(w - 1 - i, 0, 1, h, *col);
            c.rect(0, i, w, 1, *col);
            c.rect(0, h - 1 - i, w, 1, *col);
        }
        let (px, py) = (cfg.x.unwrap_or(0) as i32, cfg.y.unwrap_or(0) as i32);
        c.frame(px + 6, py + 6, crate::ui::W as i32 - 12, crate::ui::H as i32 - 12, 2, 0xffd000);
        text.draw(&mut c, Face::Title, 40, w / 2 - 40, 60, 0xffffff, "TOP");
        text.draw(&mut c, Face::Title, 40, 14, h / 2, 0xffffff, "LEFT");
        text.draw(&mut c, Face::Body, 21, 14, 30, 0xffffff, "edges: 1st column/row red, 2nd green, 3rd blue");
        let bars = [(0xff0000, "RED"), (0x00ff00, "GREEN"), (0x0000ff, "BLUE"), (0xffffff, "WHITE")];
        for (i, (col, name)) in bars.iter().enumerate() {
            let x = 40 + i as i32 * 170;
            c.rect(x, 110, 150, 70, *col);
            text.draw(&mut c, Face::Body, 21, x + 10, 205, 0xffffff, name);
        }
        let info = fb.info();
        let mut y = 260;
        let mut line = String::new();
        for word in info.split(' ') {
            if text.width(Face::Body, 18, &(line.clone() + word)) > w - 60 {
                text.draw(&mut c, Face::Body, 18, 30, y, 0xe0e0e0, &line);
                y += 26;
                line.clear();
            }
            line += word;
            line += " ";
        }
        text.draw(&mut c, Face::Body, 18, 30, y, 0xe0e0e0, &line);
        text.draw(&mut c, Face::Body, 18, 30, y + 40, 0xffd000, &format!("yellow frame: the {}x{} picture at x={px} y={py}", crate::ui::W, crate::ui::H));
    }
    fb.present_at(&buf, sw, sh, (0, 0));
    println!("{}", fb.info());
    std::thread::sleep(Duration::from_secs(secs));
    fb.settle();
    Ok(())
}

/// Every event of every input device for `secs` seconds, with the button it means here.
pub fn keys(cfg: &Config, secs: u64) -> Result<(), String> {
    let devices = crate::config::all_event_devices();
    let map = crate::input::Keymap::new(&cfg.keys);
    let mut b = crate::input::Buttons::open(&devices, map.clone(), true).map_err(|e| e.to_string())?;
    let names = b.names();
    println!("reading {} for {secs} s: press every button once (A B X Y L R L2 R2 START SELECT MENU, d-pad, volume, power, lid)", names.join(", "));
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        let left = end.saturating_duration_since(Instant::now()).as_millis() as i32;
        for (dev, t, code, value) in b.wait_raw(left.max(1)) {
            if t == 0 {
                continue; // EV_SYN
            }
            let key = if t == 1 { map.key(code).map_or("-".to_string(), |k| format!("{k:?}")) } else { String::new() };
            println!("{} type={t} code={code} value={value} {key}", names[dev]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_detection_prefers_hall_sensor_or_event1_for_flip() {
        let dir = std::env::temp_dir().join(format!(
            "pocket-mini-probe-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let hall = dir.join("hallvalue");
        let event1 = dir.join("event1");
        let axp = dir.join("axp_test");

        assert_eq!(model_from(&hall, &event1, &axp), "MY283 Miyoo Mini (or not a Miyoo)");

        std::fs::write(&axp, "").unwrap();
        assert_eq!(model_from(&hall, &event1, &axp), "MY354 Miyoo Mini+");

        std::fs::write(&hall, "1\n").unwrap();
        assert_eq!(model_from(&hall, &event1, &axp), "MY285 Miyoo Mini Flip");

        std::fs::remove_file(&hall).unwrap();
        std::fs::write(&event1, "").unwrap();
        assert_eq!(model_from(&hall, &event1, &axp), "MY285 Miyoo Mini Flip");

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
