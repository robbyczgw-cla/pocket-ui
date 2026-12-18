//! Settings › Help & tools › Discord & feedback: the real program paints the page, and the picture it writes holds a QR code
//! a phone reads. On every screen size a player has (the RG35XX Plus's 640x480 painted natively at half the canvas, the
//! CubeXX's 720x720, 960x720 reduced by four to three, the Brick's 1024x768, 1280x720 and 1920x1080, and Android's
//! handheld view), in Normal and Large, in Retro and Barlow letters:
//!
//! - the code stands on whole screen pixels, every module the same number of them and every pixel of a module exactly black
//!   or white as the invite's matrix says, with the four modules of white quiet zone round it (no blurred reduction, no
//!   word or picture painted over it),
//! - its matrix is the invite of README.md, not Report a problem's download address,
//! - the short address is on the picture whole, no line is cut with "…", nothing runs into another string or off the
//!   picture (`POCKETUI_TEXT_BOXES` `O`/`V`/`E`), and no word stands on the code.
//!
//! `COMMUNITY_SHOTS=<dir>` keeps the pictures. Needs python3 on Linux without a compositor (scripts/wayland-stub.py).
#![cfg(target_os = "linux")]
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
include!("common/shelf_library.rs");

const INVITE: &str = "https://discord.gg/sDqUV4M49g";
const SHORT: &str = "discord.gg/sDqUV4M49g";

/// (size, device, Android's handheld view)
const SCREENS: &[(&str, &str, bool)] = &[
    ("640x480", "rg35xx-plus", false),
    ("720x720", "rgcubexx", false),
    ("960x720", "rg35xx-plus", false),
    ("1024x768", "brick", false),
    ("1280x720", "smartpro", false),
    ("1920x1080", "rg35xx-plus", false),
    ("1920x1080", "rg35xx-plus", true),
];

struct Shot {
    /// The QR code's white square in the canvas's pixels, and the canvas's size.
    mark: Option<([i32; 4], (i32, i32))>,
    visible: Vec<String>,
    faults: Vec<String>,
    /// Strings painted, with their boxes in canvas pixels (`POCKETUI_NAV_PROBE`).
    placed: Vec<(String, [i32; 4])>,
    png: (u32, u32, Vec<u8>),
}

fn shot(lib: &Path, stub: &Option<Stub>, (size, device, android): (&str, &str, bool), lang: &str, text: &str, font: &str) -> Shot {
    let name = format!("community-{size}-{device}{}-{lang}-{text}-{font}", if android { "-android" } else { "" });
    let png = lib.join(format!("{name}.png"));
    let (visible, boxes, nav) = (lib.join(format!("{name}.vis")), lib.join(format!("{name}.box")), lib.join(format!("{name}.nav")));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    if android {
        cmd.env("POCKETUI_ANDROID_PROFILE", "1");
    }
    // Retro's other letters (settings.json `retro_letters`), for the pictures a person looks at.
    let settings = lib.join("data/settings.json");
    let kept = std::fs::read_to_string(&settings).ok();
    if font == "pixelify" {
        let mut v: serde_json::Value = kept.as_deref().and_then(|s| serde_json::from_str(s).ok()).unwrap_or_else(|| serde_json::json!({}));
        v["retro_letters"] = "pixelify".into();
        std::fs::write(&settings, v.to_string()).unwrap();
    }
    let font_env = if font == "pixelify" { "retro" } else { font };
    let out = cmd
        .args(["--snapshot", "settings:community", png.to_str().unwrap()])
        .env("POCKETUI_DEVICE", device)
        .env("POCKETUI_SHARES", "1")
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", lang)
        .env("POCKETUI_FONT", font_env)
        .env("POCKETUI_TEXT_SIZE", text)
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_VISIBLE_TEXT", &visible)
        .env("POCKETUI_TEXT_BOXES", &boxes)
        .env("POCKETUI_NAV_PROBE", &nav)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", lib.join("data"))
        .output()
        .expect("run pocket-ui");
    if font == "pixelify" {
        match &kept {
            Some(k) => std::fs::write(&settings, k).unwrap(),
            None => drop(std::fs::remove_file(&settings)),
        }
    }
    assert!(out.status.success() && png.exists(), "{name}: {}", String::from_utf8_lossy(&out.stderr));
    if let Some(dir) = std::env::var_os("COMMUNITY_SHOTS") {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::copy(&png, Path::new(&dir).join(png.file_name().unwrap()));
    }
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    let channels = info.color_type.samples();
    let rgb: Vec<u8> = buf[..info.buffer_size()].chunks(channels).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let _ = std::fs::remove_file(&png);
    let mark = String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.strip_prefix("share community-qr ")).last().map(|l| {
        let f: HashMap<&str, &str> = l.split_whitespace().filter_map(|p| p.split_once('=')).collect();
        let n = |k: &str| f[k].parse::<i32>().unwrap();
        let (cw, ch) = f["canvas"].split_once('x').unwrap();
        ([n("x"), n("y"), n("w"), n("h")], (cw.parse().unwrap(), ch.parse().unwrap()))
    });
    let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default().lines().map(str::to_string).collect::<Vec<_>>();
    let faults = read(&boxes).into_iter().filter(|l| l.starts_with("O\t") || l.starts_with("V\t") || l.starts_with("E\t")).collect();
    let placed = read(&nav)
        .into_iter()
        .filter_map(|l| {
            let mut it = l.splitn(5, '\t');
            let nums: Vec<i32> = (0..4).filter_map(|_| it.next()?.parse().ok()).collect();
            let s = it.next()?.to_string();
            (nums.len() == 4 && !s.starts_with('‹')).then(|| (s, [nums[0], nums[1], nums[2], nums[3]]))
        })
        .collect();
    Shot { mark, visible: read(&visible), faults, placed, png: (info.width, info.height, rgb) }
}

fn setup() -> (tempfile::TempDir, Option<Stub>, PathBuf) {
    let tmp = tempfile::Builder::new().prefix("pui-community-").tempdir().unwrap();
    let stub = wayland(tmp.path());
    let lib = library_in(&tmp.path().join("lib"), None, "shelf");
    (tmp, stub, lib)
}

/// The QR code in the picture, module by module, against the invite's own matrix: every pixel of a module the one
/// colour the matrix says, the quiet zone white. `None` when it holds; else what is wrong.
fn read_code(s: &Shot, what: &str) -> Result<(), String> {
    let Some(([x, y, w, h], (cw, ch))) = s.mark else { return Err(format!("{what}: no QR code marked")) };
    let (pw, ph, px) = (&s.png.0, &s.png.1, &s.png.2);
    let (pw, ph) = (*pw as i32, *ph as i32);
    // Canvas pixels to the picture's: the picture is the screen.
    let to = |v: i32, c: i32, p: i32| -> Option<i32> { (v * p % c == 0).then_some(v * p / c) };
    let (Some(sx), Some(sy), Some(sw), Some(sh)) = (to(x, cw, pw), to(y, ch, ph), to(w, cw, pw), to(h, ch, ph)) else {
        return Err(format!("{what}: the code's square {x},{y} {w}x{h} on {cw}x{ch} falls between the {pw}x{ph} screen's pixels"));
    };
    let code = qrcode::QrCode::with_error_correction_level(INVITE, qrcode::EcLevel::M).unwrap();
    let n = code.width() as i32;
    let m = n + 8;
    if sw != sh || sw % m != 0 {
        return Err(format!("{what}: {sw}x{sh} screen pixels for {m} modules: not whole modules"));
    }
    let cell = sw / m;
    if cell < 2 {
        return Err(format!("{what}: a module is {cell} screen pixel, too small to scan from a screen"));
    }
    let colors = code.to_colors();
    let mut wrong = 0;
    let mut first = None;
    for my in 0..m {
        for mx in 0..m {
            let (qx, qy) = (mx - 4, my - 4);
            let dark = (0..n).contains(&qx) && (0..n).contains(&qy) && colors[(qy * n + qx) as usize] == qrcode::Color::Dark;
            let want = if dark { [0u8, 0, 0] } else { [255u8, 255, 255] };
            for yy in 0..cell {
                for xx in 0..cell {
                    let (gx, gy) = (sx + mx * cell + xx, sy + my * cell + yy);
                    // The white square's round corners lie in the quiet zone, outside the code's modules.
                    let corner = (mx == 0 || mx == m - 1) && (my == 0 || my == m - 1);
                    if corner || gx < 0 || gy < 0 || gx >= pw || gy >= ph {
                        continue;
                    }
                    let i = ((gy * pw + gx) * 3) as usize;
                    if px[i..i + 3] != want {
                        wrong += 1;
                        first.get_or_insert((mx, my, gx, gy, [px[i], px[i + 1], px[i + 2]], want));
                    }
                }
            }
        }
    }
    match first {
        None => Ok(()),
        Some((mx, my, gx, gy, got, want)) => Err(format!(
            "{what}: {wrong} pixels of the code are not its matrix's colour (module {mx},{my} at {gx},{gy}: {got:?}, wants {want:?}); cell {cell}"
        )),
    }
}

fn check(s: &Shot, what: &str, bad: &mut Vec<String>, english: bool) {
    if let Err(e) = read_code(s, what) {
        bad.push(e);
    }
    for l in s.visible.iter().filter(|l| l.ends_with('…')) {
        bad.push(format!("{what}: cut \"{l}\""));
    }
    bad.extend(s.faults.iter().map(|f| format!("{what}: {}", f.replace('\t', " | "))));
    if !s.visible.iter().any(|l| l == SHORT) {
        bad.push(format!("{what}: the address {SHORT} is not on the picture whole: {:?}", s.visible));
    }
    for line in if english { &["Come say hi", "Report a problem"][..] } else { &["Discord"][..] } {
        if !s.visible.iter().any(|l| l.contains(line)) {
            bad.push(format!("{what}: no line with \"{line}\""));
        }
    }
    if let Some(([x, y, w, h], _)) = s.mark {
        for (t, [x0, y0, x1, y1]) in &s.placed {
            if *x0 < x + w && *x1 > x && *y0 < y + h && *y1 > y {
                bad.push(format!("{what}: \"{t}\" stands on the code"));
            }
        }
    }
}

#[test]
fn the_discord_code_reads_as_the_invite_on_every_screen_text_size_and_letters() {
    let (_tmp, stub, lib) = setup();
    let mut bad = Vec::new();
    // English in both sizes; German, the longest of the languages, in Large.
    for screen in SCREENS {
        for (lang, text) in [("en", "normal"), ("en", "large"), ("de", "large")] {
            let pixelify = std::env::var_os("COMMUNITY_SHOTS").is_some();
            for font in ["retro", "barlow", "pixelify"].into_iter().filter(|f| pixelify || *f != "pixelify") {
                let what = format!("{} {}{} {lang} {text} {font}", screen.0, screen.1, if screen.2 { " android" } else { "" });
                let s = shot(&lib, &stub, *screen, lang, text, font);
                if let Some(([.., w, _], (_, ch))) = s.mark {
                    println!("{what}: code {w} of {ch} lines");
                }
                check(&s, &what, &mut bad, lang == "en");
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The two codes stay apart: Report a problem's download page still offers the report's own address, and this page never
/// shows it (a player who scans to send a report must get the file, one who scans to chat must get Discord).
#[test]
fn the_report_download_code_is_not_the_discord_code() {
    let report = qrcode::QrCode::with_error_correction_level("http://203.0.113.9:41234/abcdefghijklmnopqrstuvwxyz/report-2026-11-08-120000.zip", qrcode::EcLevel::M).unwrap();
    let discord = qrcode::QrCode::with_error_correction_level(INVITE, qrcode::EcLevel::M).unwrap();
    assert_ne!(report.to_colors(), discord.to_colors());
    let (_tmp, stub, lib) = setup();
    let s = shot(&lib, &stub, SCREENS[0], "en", "normal", "retro");
    assert!(read_code(&s, "640x480").is_ok(), "{:?}", read_code(&s, "640x480"));
    assert!(!s.visible.iter().any(|l| l.contains("http://") || l.contains(".zip")), "{:?}", s.visible);
}
