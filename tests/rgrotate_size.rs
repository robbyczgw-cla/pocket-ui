//! The Anbernic RG Rotate's 3.95" 720x720 screen (about 10.2 pixels a millimetre) is laid out at 1440x1440: in Settings,
//! the pause menu and the keyboards its rows and keys came out a fifth smaller than on an RG35XX Plus, and smaller still
//! than on a Brick or an RG556 (on the device: "everything too small"). Its pages are painted 1.3 larger
//! (`type_scale::SQUARE_PAGE`) and its keys taller (`type_scale::keyboard_key`). Rendered with the real binary as the
//! Rotate (`POCKETUI_DEVICE=rgrotate`), measured on the 720x720 picture it shows: the selected row and the selected key
//! are tall enough to read and tap, and no string runs into another or off its page (`POCKETUI_TEXT_BOXES`).
//! The RG CubeXX (H700) has the same panel and the same sizes since 01.12.2026 (`type_scale::square_720`); it is checked the
//! same way, and so are the dArkOS port's square boards (Powkiddy RGB30, the square R36 models, an unknown square board) in
//! the `brick` build as the port runs them (`POCKETUI_HOST=darkos`). Needs python3 and, on Linux without a compositor,
//! scripts/wayland-stub.py.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

include!("common/root.rs");

struct Stub(Child);
impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Screen pixels a millimetre on the Rotate: 720 over 70.9 mm (3.95" diagonal, square).
const PX_PER_MM: f32 = 10.15;

/// The 720x720 RGB picture of `state` on the Rotate in `text_size`, and the text-box findings.
fn shot(bin: &Path, socket: &Path, tmp: &Path, device: &str, state: &str, text_size: &str) -> (Vec<u8>, u32, String) {
    shot_in(bin, socket, tmp, device, state, text_size, "en", "", &[])
}

/// `shot` in `lang`, in the look `theme` ("dark", "light"; "" the default) with `env` on top (the dArkOS port's
/// `POCKETUI_HOST`).
#[allow(clippy::too_many_arguments)]
fn shot_in(bin: &Path, socket: &Path, tmp: &Path, device: &str, state: &str, text_size: &str, lang: &str, theme: &str, env: &[(&str, &str)]) -> (Vec<u8>, u32, String) {
    // A name of its own for every picture: a file of an earlier one never passes for this one's.
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("{n}-{device}-{}-{text_size}-{lang}{theme}", state.replace([':', '/'], "-"));
    let data = tmp.join(format!("data-{name}"));
    if !theme.is_empty() {
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("settings.json"), format!("{{\"appearance\":\"{theme}\"}}")).unwrap();
    }
    let png = tmp.join(format!("{name}.png"));
    let boxes = tmp.join(format!("{name}.box"));
    let out = Command::new(bin)
        .args(["--snapshot", state, png.to_str().unwrap()])
        .envs(env.iter().copied())
        .env("WAYLAND_DISPLAY", socket)
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_DEVICE", device)
        .env("POCKETUI_LANG", lang)
        .env("POCKETUI_TEXT_SIZE", text_size)
        .env("POCKETUI_TEXT_BOXES", &boxes)
        // Full and charging: the widest status pill ("100%, charging"), which the manual's page line ran into.
        .env("POCKETUI_BATTERY", battery(tmp))
        .env("POCKETUI_DATA", &data)
        .output()
        .unwrap();
    assert!(out.status.success() && png.exists(), "{state}/{text_size}: {}", String::from_utf8_lossy(&out.stderr));
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (720, 720), "{device} {state}: the 720x720 panel");
    let step = info.line_size / info.width as usize;
    let rgb = buf[..info.buffer_size()].chunks(step).flat_map(|p| p[..3].to_vec()).collect();
    // Written for every picture, empty when nothing runs together: missing, the check would pass unseen.
    (rgb, info.width, std::fs::read_to_string(&boxes).unwrap_or_else(|e| panic!("{state}/{text_size}: no text-box record: {e}")))
}

/// A battery folder as sysfs has it, full and on the charger.
fn battery(tmp: &Path) -> PathBuf {
    let dir = tmp.join("battery");
    std::fs::create_dir_all(&dir).unwrap();
    for (file, value) in [("capacity", "100"), ("status", "Charging"), ("present", "1"), ("online", "1")] {
        std::fs::write(dir.join(file), format!("{value}\n")).unwrap();
    }
    dir
}

/// The tallest run of light pixels (the selected row's pill, the selected key, in the dark look) in any column.
fn tallest_light(rgb: &[u8], w: u32) -> i32 {
    let h = rgb.len() as u32 / 3 / w;
    let light = |x: u32, y: u32| rgb[((y * w + x) * 3) as usize..][..3].iter().all(|&v| v > 200);
    (0..w)
        .map(|x| {
            let (mut best, mut run) = (0, 0);
            for y in 0..h {
                run = if light(x, y) { run + 1 } else { 0 };
                best = best.max(run);
            }
            best
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn the_rotates_rows_and_keys_are_large_enough_to_read_and_tap_and_nothing_runs_together() {
    square_720_is_large_enough("rgrotate");
}

/// The RG CubeXX has the same 3.95" 720x720 panel on an H700 (`type_scale::square_720`): the same sizes.
#[test]
fn the_cubexxs_rows_and_keys_are_as_large_as_the_rotates_and_nothing_runs_together() {
    square_720_is_large_enough("rgcubexx");
}

fn square_720_is_large_enough(device: &str) {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("wayland");
    let _stub = Stub(Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap());
    test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")));
    let mm = |px: i32| px as f32 / PX_PER_MM;

    // Large, the Rotate's text size: the selected Settings row's pill 4.0 mm high (it was 3.3 mm, 34 px), a key 5.3 mm
    // (it was 4.1 mm, 42 px).
    let (rgb, w, _) = shot(&bin, &socket, tmp.path(), device, "settings", "large");
    let row = tallest_light(&rgb, w);
    assert!(row >= 40, "{device}: the selected Settings row: {row} px, {:.1} mm", mm(row));
    let (rgb, w, _) = shot(&bin, &socket, tmp.path(), device, "setup:wifi:dda", "large");
    let key = tallest_light(&rgb, w);
    assert!(key >= 50, "{device}: the selected key of the Wi-Fi password: {key} px, {:.1} mm", mm(key));
    // Normal too (the owner may choose it): the row grows with the page (it was 29 px, 2.9 mm).
    let (rgb, w, _) = shot(&bin, &socket, tmp.path(), device, "settings", "normal");
    let row = tallest_light(&rgb, w);
    assert!(row >= 37, "{device}: the selected Settings row in Normal: {row} px, {:.1} mm", mm(row));

    // Nothing runs into another string or off the page on the larger pages, in either size (the manual's words ran
    // together when its layout was made outside the page's factor).
    for size in ["large", "normal"] {
        for state in ["settings", "settings:2:0", "settings:6", "menu:pocket-core", "options", "sys:power", "setup:first", "setup:wifi:dda", "achievements:password", "search:typing:mario", "manual", "about"] {
            let (_, _, boxes) = shot(&bin, &socket, tmp.path(), device, state, size);
            let bad: Vec<&str> = boxes.lines().filter(|l| ["O\t", "T\t", "E\t", "V\t"].iter().any(|p| l.starts_with(p))).collect();
            assert!(bad.is_empty(), "{device} {state} in {size}: {bad:#?}");
        }
        // Every page of the manual: its page line beside the title stops short of the status pill. (Not `T`: a bracket
        // and the link after it, "(" and "Where …", are meant to touch.)
        for page in 0..60 {
            let state = format!("manual:{page}");
            let (_, _, boxes) = shot(&bin, &socket, tmp.path(), device, &state, size);
            let bad: Vec<&str> = boxes.lines().filter(|l| ["O\t", "E\t", "V\t"].iter().any(|p| l.starts_with(p))).collect();
            assert!(bad.is_empty(), "{device} {state} in {size}: {bad:#?}");
        }
    }
}

/// A tester's R36 Ultra (720x720) on dArkOS was refused by the port's screen check, as every square board was. They run
/// now as a beta, laid out like the CubeXX: the selected Settings row as tall as the CubeXX's, and in Normal and Large,
/// dark and light, English and German no string runs into another or off its page, the pause menu included. Without the
/// square's pages (`type_scale::square_720`) the row is a fifth smaller.
#[cfg(feature = "brick")]
#[test]
fn the_dark_os_square_boards_are_laid_out_like_the_cubexx_and_nothing_runs_together() {
    let tmp = tempfile::tempdir().unwrap();
    let socket = tmp.path().join("wayland");
    let _stub = Stub(Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().unwrap());
    test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub");
    let bin = std::env::var_os("POCKETUI_NAV_BINARY").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_BIN_EXE_pocket-ui")));
    let port = [("POCKETUI_HOST", "darkos")];
    for size in ["large", "normal"] {
        let (rgb, w, _) = shot(&bin, &socket, tmp.path(), "rgcubexx", "settings", size);
        let cubexx = tallest_light(&rgb, w);
        for device in ["darkos-rgb30", "darkos-r36ultra", "darkos-generic-720"] {
            let (rgb, w, _) = shot_in(&bin, &socket, tmp.path(), device, "settings", size, "en", "", &port);
            let row = tallest_light(&rgb, w);
            eprintln!("{device} {size}: selected Settings row {row} px, the CubeXX's {cubexx} px");
            assert!(row >= cubexx - 1, "{device}: the selected Settings row in {size}: {row} px, the CubeXX's {cubexx} px");
        }
    }
    // Every look and language on one board (the rows are the same on the others, `darkos::BOARDS`).
    let device = "darkos-r36ultra";
    for look in ["dark", "light"] {
        for lang in ["en", "de"] {
            for size in ["normal", "large"] {
                for state in ["home", "settings", "settings:2:0", "settings:6", "menu:pocket-core", "options", "sys:power", "setup:first", "search:typing:mario", "manual", "about"] {
                    let (_, _, boxes) = shot_in(&bin, &socket, tmp.path(), device, state, size, lang, look, &port);
                    let bad: Vec<&str> = boxes.lines().filter(|l| ["O\t", "T\t", "E\t", "V\t"].iter().any(|p| l.starts_with(p))).collect();
                    assert!(bad.is_empty(), "{device} {state} in {size}, {look}, {lang}: {bad:#?}");
                }
            }
        }
    }
}
