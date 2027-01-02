//! Light by time of day and decorations that grow with play (docs/DESIGN.md "The room: light and decorations"), as
//! the player meets them on the made-up library (scripts/curator-fake-library.py), in the Shelf look and the Cabinet,
//! dark and light, at 640x480 and 1280x720:
//!
//! - the clock (`POCKETUI_ROOM_TIME`) changes the wood: night darker than afternoon, evening warmer, the lamp's glow;
//!   the showcase's cover and the title stay exactly as they are; with Settings → Look → Cozy extras → Light
//!   by time of day off the night looks like the afternoon;
//! - a new player (twenty minutes played) has a sprout and nothing else; a long history (66 hours, a completed game,
//!   a "100 %" sticker, 12 hours on the SNES) a big plant, the trophy, the framed "100 %" and the SNES's figurine;
//!   with Decorations off the shelf is as it always was. Nothing earned stands over a case.
//!
//! Needs python3 (and, on Linux without a compositor, scripts/wayland-stub.py), as tests/stickers_tv.rs.

use std::path::{Path, PathBuf};
use std::process::Command;

include!("common/root.rs");
const METROID: &str = "Super Metroid (Japan, USA) (En,Ja).sfc";
/// A PS2 game: its "100 %" sticker is not on the SNES row the snapshots show.
const BURNOUT: &str = "Burnout 3 - Takedown (USA).iso";

struct Stub(std::process::Child, PathBuf);

impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wayland(tmp: &Path) -> Option<Stub> {
    if !cfg!(target_os = "linux") || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|w| !w.is_empty()) {
        return None;
    }
    let path = tmp.join("wayland-stub");
    let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), path.to_str().unwrap()]).spawn().expect("python3");
    let stub = Stub(child, path);
    test_clock::wait_for(|| stub.1.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
    Some(stub)
}

fn library(tmp: &Path) -> PathBuf {
    let lib = tmp.join("lib");
    let ok = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), lib.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null())
        .status()
        .expect("python3 for scripts/curator-fake-library.py");
    assert!(ok.success());
    lib
}

/// A copy of the made-up library's data with a history: "new" (twenty minutes on one game, nothing completed) or
/// "long" (its own 66 hours, 12 hours on Super Metroid, Burnout 3 completed with a "100 %" sticker so the SNES
/// cases keep their identical status ribbons on the row under test).
fn history(lib: &Path, tmp: &Path, which: &str) -> PathBuf {
    let data = tmp.join(format!("data-{which}"));
    let _ = std::fs::remove_dir_all(&data);
    assert!(Command::new("cp").args(["-r", lib.join("data").to_str().unwrap(), data.to_str().unwrap()]).status().unwrap().success());
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(data.join("library.json")).unwrap()).unwrap();
    let games = json["games"].as_object_mut().unwrap();
    if which == "new" {
        for g in games.values_mut() {
            g["secs"] = serde_json::json!(0);
            if g["status"] == serde_json::json!("completed") {
                g["status"] = serde_json::json!("playing");
            }
        }
        games.values_mut().next().unwrap()["secs"] = serde_json::json!(1200);
    } else {
        let key = games.keys().find(|k| k.ends_with(METROID)).expect("Super Metroid in the made-up library").clone();
        games[&key]["secs"] = serde_json::json!(12 * 3600);
        // Keep Super Metroid's status equal to "new" so its cloth bookmark ribbon does not flip colour on the SNES shelf.
        games[&key]["status"] = serde_json::json!("playing");
        let key = games.keys().find(|k| k.ends_with(BURNOUT)).expect("Burnout 3 in the made-up library").clone();
        games[&key]["status"] = serde_json::json!("completed");
        games[&key]["case"] = serde_json::json!({ "100": true });
    }
    std::fs::write(data.join("library.json"), json.to_string()).unwrap();
    data
}

struct Shot {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

impl Shot {
    fn at(&self, x: i32, y: i32) -> (u8, u8, u8) {
        let i = ((y * self.w + x) * 3) as usize;
        (self.px[i], self.px[i + 1], self.px[i + 2])
    }

    /// Mean (r, g, b) over the rectangle.
    fn mean(&self, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> (f32, f32, f32) {
        let (mut r, mut g, mut b, mut n) = (0f32, 0f32, 0f32, 0f32);
        for y in y0.max(0)..y1.min(self.h) {
            for x in x0.max(0)..x1.min(self.w) {
                let p = self.at(x, y);
                (r, g, b, n) = (r + p.0 as f32, g + p.1 as f32, b + p.2 as f32, n + 1.0);
            }
        }
        (r / n, g / n, b / n)
    }

    fn count(&self, (x0, y0, x1, y1): (i32, i32, i32, i32), pred: impl Fn((u8, u8, u8)) -> bool) -> usize {
        let mut n = 0;
        for y in y0.max(0)..y1.min(self.h) {
            for x in x0.max(0)..x1.min(self.w) {
                n += usize::from(pred(self.at(x, y)));
            }
        }
        n
    }

    fn same(&self, other: &Shot, (x0, y0, x1, y1): (i32, i32, i32, i32)) -> bool {
        (y0..y1).all(|y| (x0..x1).all(|x| self.at(x, y) == other.at(x, y)))
    }

    /// The same picture under the status corner's clock (the minute may turn between two snapshots).
    fn same_below_clock(&self, other: &Shot) -> bool {
        self.same(other, (0, self.h / 8, self.w, self.h))
    }

    /// The cabinet's top board under the showcase: rows a little under its top edge, between the case shown and the TV.
    fn board(&self) -> (i32, i32, i32, i32) {
        let (x, page) = (self.w / 2, self.at(self.w / 2, self.h / 4));
        let top = (self.h / 4..self.h).find(|&y| self.at(x, y) != page).expect("the cabinet's top board");
        (self.w * 35 / 100, top + 4, self.w * 65 / 100, top + 12)
    }
}

#[allow(clippy::too_many_arguments)]
fn shot(tmp: &Path, lib: &Path, data: &Path, stub: &Option<Stub>, look: &str, appearance: &str, size: &str, time: &str, extras: serde_json::Value) -> Shot {
    let settings = data.join("settings.json");
    let mut json: serde_json::Value = std::fs::read_to_string(&settings).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({}));
    json["theme"] = serde_json::json!(look);
    json["appearance"] = serde_json::json!(appearance);
    json["onboarded"] = serde_json::json!(true);
    json["extras"] = extras;
    std::fs::write(&settings, json.to_string()).unwrap();
    let png = tmp.join(format!("{look}-{appearance}-{size}-{}.png", time.replace(':', "")));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let state = format!("shelf:snes:{look}:games:0");
    let out = cmd
        .args(["--snapshot", &state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", data)
        .env("POCKETUI_ROOM_TIME", time)
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success() && png.exists(), "{state} at {size}: {}", String::from_utf8_lossy(&out.stderr));
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    Shot { w: info.width as i32, h: info.height as i32, px: buf }
}

/// Light and decorations on; the window, which shows the sky now and has its own test
/// (`the_window_shows_the_sky_now_and_leaves_the_rest_alone`), off: its sky changes with the clock on purpose and its
/// pumpkin is as orange as a trophy is gold. The evening TV glow (tests/ritual_tv.rs) off too: it lights the cabinet
/// after dark on purpose.
fn on() -> serde_json::Value {
    serde_json::json!({ "window": false, "evening_tv_glow": false })
}

#[test]
fn the_clock_lights_the_wood_and_leaves_covers_and_text_alone() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let lib = library(&tmp);
    let data = history(&lib, &tmp, "long");
    for (size, appearance) in [("640x480", "dark"), ("1280x720", "dark"), ("1280x720", "light")] {
        let noon = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "15:00", on());
        let evening = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "20:00", on());
        let night = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "02:00", on());
        let (w, h) = (noon.w, noon.h);
        // The cabinet's top board (wood only; the lamp's glow stays inside its compartment).
        let board = noon.board();
        let (n, e, d) = (noon.mean(board), evening.mean(board), night.mean(board));
        let luma = |c: (f32, f32, f32)| c.0 * 0.3 + c.1 * 0.6 + c.2 * 0.1;
        assert!(luma(d) < luma(n) - 3.0, "{size} {appearance}: the night is darker on the wood ({d:?} vs {n:?})");
        assert!(e.0 - e.2 > n.0 - n.2 + 2.0, "{size} {appearance}: the evening is warmer ({e:?} vs {n:?})");
        assert!(luma(d) > luma(n) * 0.8, "{size} {appearance}: subtle, never dark ({d:?} vs {n:?})");
        // The title and the showcase's case (top left) stay exactly as they are.
        assert!(night.same(&noon, (0, 0, w / 4, h * 4 / 10)), "{size} {appearance}: the title or the cover changed");
        // Switched off, the night is the afternoon.
        let off = serde_json::json!({ "time_of_day_light": false, "window": false, "evening_tv_glow": false });
        let night_off = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "02:00", off.clone());
        let noon_off = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "15:00", off);
        assert!(night_off.same_below_clock(&noon_off), "{size} {appearance}: light by time of day off");
    }
}

#[test]
fn decorations_grow_with_play_and_never_stand_over_a_case() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let lib = library(&tmp);
    let (new, long) = (history(&lib, &tmp, "new"), history(&lib, &tmp, "long"));
    let gold = |(r, g, b): (u8, u8, u8)| r > 190 && g > 140 && b < 90 && r as i32 > b as i32 + 110;
    let green = |(r, g, b): (u8, u8, u8)| g > 70 && g as i32 > r as i32 + 15 && g as i32 > b as i32 + 15;
    for (size, appearance) in [("640x480", "dark"), ("1280x720", "dark"), ("1280x720", "light")] {
        let a = shot(&tmp, &lib, &new, &stub, "shelf", appearance, size, "15:00", on());
        let b = shot(&tmp, &lib, &long, &stub, "shelf", appearance, size, "15:00", on());
        let (w, h) = (a.w, a.h);
        // The shelf's right part, past the middle of its row (the SNES cases are grey, none has a sticker here). On a short
        // screen painted natively (the Smart Pro's 1280x720, since 13.11.2026) the cases are smaller and the decorations
        // stand from 46 % of the width; the cases end before 45 %.
        let short = h < 900 && w >= 1024;
        let (cases_end, shelf_from) = if short { (w * 44 / 100, w * 45 / 100) } else { (w * 6 / 10, w * 6 / 10) };
        let shelf = (shelf_from, h / 2, w, h - h / 8);
        let (gold_a, gold_b) = (a.count(shelf, gold), b.count(shelf, gold));
        assert!(gold_a < 20 && gold_b > 60, "{size} {appearance}: the trophy only with a completed game ({gold_a} / {gold_b})");
        // A sprout for the new player, the big plant for the long history (at 640x480 and on a short screen the row leaves
        // room for a cactus only, as on the Brick).
        let (green_a, green_b) = (a.count(shelf, green), b.count(shelf, green));
        if w >= 1280 && !short {
            assert!(green_a > 10, "{size} {appearance}: the sprout ({green_a})");
            assert!(green_b > green_a * 4 + 100, "{size} {appearance}: a sprout grows into a big plant ({green_a} / {green_b})");
        }
        // The cases themselves are the same in both.
        assert!(a.same(&b, (0, h / 2, cases_end, h - h / 6)), "{size} {appearance}: something earned stands over the cases");
        // Decorations off: the shelf as it always was, whatever was played.
        let off = serde_json::json!({ "decorations": false, "window": false });
        let c = shot(&tmp, &lib, &new, &stub, "shelf", appearance, size, "15:00", off.clone());
        let d = shot(&tmp, &lib, &long, &stub, "shelf", appearance, size, "15:00", off);
        assert!(c.same_below_clock(&d), "{size} {appearance}: decorations off");
    }
    // The Cabinet: the SNES shelf's figurine and the plant beside it show there too.
    for size in ["640x480", "1280x720"] {
        let a = shot(&tmp, &lib, &new, &stub, "cabinet", "dark", size, "15:00", on());
        let b = shot(&tmp, &lib, &long, &stub, "cabinet", "dark", size, "15:00", on());
        let changed = a.px.chunks(3).zip(b.px.chunks(3)).filter(|(p, q)| p != q).count();
        assert!(changed > 300, "{size}: the Cabinet shows what was earned ({changed} pixels)");
    }
}

/// The window is taken off for 0.6 (19.11.2026: out of place in the room; `Extra::built`): even with its switch on
/// (as it starts, and as a settings.json from before says), the Cabinet at noon and at night (the room's light and the
/// evening TV glow off) is the same picture, and the same as with the window off: no window on the wall anywhere.
#[test]
fn the_window_is_taken_off_and_the_room_is_as_before() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let lib = library(&tmp);
    let data = history(&lib, &tmp, "long");
    let still = serde_json::json!({ "time_of_day_light": false, "evening_tv_glow": false, "window": true });
    let without = serde_json::json!({ "time_of_day_light": false, "evening_tv_glow": false, "window": false });
    for (size, appearance) in [("640x480", "dark"), ("1280x720", "light")] {
        let noon = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "12:00", still.clone());
        let night = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "23:30", still.clone());
        let off = shot(&tmp, &lib, &data, &stub, "cabinet", appearance, size, "12:00", without.clone());
        assert!(night.same_below_clock(&noon), "{size} {appearance}: no sky that changes with the clock");
        assert!(noon.same_below_clock(&off), "{size} {appearance}: switched on or off, no window");
    }
}

fn shot_theme(
    tmp: &Path,
    lib: &Path,
    data: &Path,
    stub: &Option<Stub>,
    state: &str,
    look: &str,
    colours: &str,
    appearance: &str,
    size: &str,
    extras: serde_json::Value,
) -> Shot {
    let settings = data.join("settings.json");
    let mut json: serde_json::Value = std::fs::read_to_string(&settings)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    json["theme"] = serde_json::json!(look);
    json["colours"] = serde_json::json!(colours);
    json["appearance"] = serde_json::json!(appearance);
    json["seasons"] = serde_json::json!("off");
    json["onboarded"] = serde_json::json!(true);
    json["extras"] = extras;
    std::fs::write(&settings, json.to_string()).unwrap();
    let tag = state.replace([':', '='], "-");
    let png = tmp.join(format!("deco-{colours}-{look}-{tag}-{size}.png"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
    if let Some(s) = stub {
        cmd.env("WAYLAND_DISPLAY", &s.1);
    }
    let out = cmd
        .args(["--snapshot", state, png.to_str().unwrap()])
        .env("POCKETUI_MOCK", "1")
        .env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .env("POCKETUI_LANG", "en")
        .env("POCKETUI_SNAPSHOT_SIZE", size)
        .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
        .env("POCKETUI_DATA", data)
        .env("POCKETUI_ROOM_TIME", "15:00")
        .output()
        .expect("run pocket-ui");
    assert!(out.status.success() && png.exists(), "{colours}/{look}/{state}: {}", String::from_utf8_lossy(&out.stderr));
    let mut reader = png::Decoder::new(std::fs::File::open(&png).unwrap()).read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgb);
    Shot { w: info.width as i32, h: info.height as i32, px: buf }
}

/// Structural pixel guard across every theme (Firefly, 80s, 90s, 2000s, Cocoa, Pea): with Decorations Off,
/// zero shelf props, bookends, earned milestones, or era room lamps (including Firefly's lantern) are painted
/// on Shelf, Cabinet, or the lower dual-screen console deck.
#[test]
fn decorations_off_hides_all_props_and_lamps_across_all_themes() {
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let lib = library(&tmp);
    let data = history(&lib, &tmp, "long");
    let data_new = history(&lib, &tmp, "new");
    let deco_on = serde_json::json!({ "decorations": true, "window": false, "evening_tv_glow": false, "time_of_day_light": false });
    let deco_off = serde_json::json!({ "decorations": false, "window": false, "evening_tv_glow": false, "time_of_day_light": false });

    let diff_count = |a: &Shot, b: &Shot, (x0, y0, x1, y1): (i32, i32, i32, i32)| -> usize {
        let mut n = 0;
        for y in y0.max(0)..y1.min(a.h) {
            for x in x0.max(0)..x1.min(a.w) {
                if a.at(x, y) != b.at(x, y) {
                    n += 1;
                }
            }
        }
        n
    };
    // Counts pixels inside a uniform wall/shelf band that jump strongly from the rightmost reference column of each row
    // (a smooth wall or wood backdrop has zero horizontal spread; a painted prop sprite creates hundreds of contrast pixels).
    let sprite_pixels = |s: &Shot, (x0, y0, x1, y1): (i32, i32, i32, i32)| -> usize {
        let mut n = 0;
        for y in y0.max(0)..y1.min(s.h) {
            let base = s.at(x1.min(s.w) - 1, y);
            for x in x0.max(0)..x1.min(s.w) {
                let p = s.at(x, y);
                let delta = p.0.abs_diff(base.0) as u32 + p.1.abs_diff(base.1) as u32 + p.2.abs_diff(base.2) as u32;
                if delta > 48 {
                    n += 1;
                }
            }
        }
        n
    };

    // 1. Shelf look across all themes: props & bookend appear with Decorations On, and 0 sprite pixels remain right of the cases when Off.
    for colours in ["firefly", "eighties", "nineties", "two-thousands", "cocoa", "pea"] {
        let on_s = shot_theme(&tmp, &lib, &data, &stub, "shelf:snes:shelf:games:0", "shelf", colours, "dark", "1024x768", deco_on.clone());
        let off_s = shot_theme(&tmp, &lib, &data, &stub, "shelf:snes:shelf:games:0", "shelf", colours, "dark", "1024x768", deco_off.clone());
        let off_new_s = shot_theme(&tmp, &lib, &data_new, &stub, "shelf:snes:shelf:games:0", "shelf", colours, "dark", "1024x768", deco_off.clone());
        let prop_zone = (on_s.w * 75 / 100, on_s.h * 56 / 100, on_s.w * 95 / 100, on_s.h * 86 / 100);
        let removed = diff_count(&on_s, &off_s, prop_zone);
        assert!(removed > 300, "{colours} shelf: Decorations Off must remove shelf props/bookend (diff {removed})");
        let leftover = sprite_pixels(&off_s, prop_zone);
        assert_eq!(leftover, 0, "{colours} shelf: Decorations Off left {leftover} sprite pixels in the open shelf zone");
        assert!(off_s.same_below_clock(&off_new_s), "{colours} shelf: Decorations Off must ignore play history");
    }

    // 2. Cabinet look across all era themes (Firefly lantern + 80s/90s/2000s lamps) and Cocoa/Pea.
    for colours in ["firefly", "eighties", "nineties", "two-thousands", "cocoa", "pea"] {
        let on_c = shot_theme(&tmp, &lib, &data, &stub, "shelf:snes:cabinet:games:0", "cabinet", colours, "dark", "1280x720", deco_on.clone());
        let off_c = shot_theme(&tmp, &lib, &data, &stub, "shelf:snes:cabinet:games:0", "cabinet", colours, "dark", "1280x720", deco_off.clone());
        let off_new_c = shot_theme(&tmp, &lib, &data_new, &stub, "shelf:snes:cabinet:games:0", "cabinet", colours, "dark", "1280x720", deco_off.clone());
        let shelf_props_zone = (on_c.w * 48 / 100, on_c.h * 56 / 100, on_c.w * 92 / 100, on_c.h * 88 / 100);
        let removed_shelf = diff_count(&on_c, &off_c, shelf_props_zone);
        assert!(removed_shelf > 300, "{colours} cabinet: Decorations Off must remove shelf props/bookends (diff {removed_shelf})");
        assert!(off_c.same_below_clock(&off_new_c), "{colours} cabinet: Decorations Off must ignore play history");
        if matches!(colours, "firefly" | "eighties" | "nineties" | "two-thousands") {
            // Top showcase board beside the console/TV where the era room lamp (e.g. Firefly lantern) sits.
            let lamp_zone = (on_c.w * 54 / 100, on_c.h * 28 / 100, on_c.w * 80 / 100, on_c.h * 54 / 100);
            let removed_lamp = diff_count(&on_c, &off_c, lamp_zone);
            assert!(removed_lamp > 1000, "{colours} cabinet: Decorations Off must remove the era room lamp & glow (diff {removed_lamp})");
            if colours == "firefly" {
                let day = |extras| shot_theme(&tmp, &lib, &data, &stub, "shelf:snes:cabinet:games:0", "cabinet", colours, "light", "1280x720", extras);
                let (unlit, bare) = (day(deco_on.clone()), day(deco_off.clone()));
                let glass = diff_count(&unlit, &bare, lamp_zone);
                assert!(glass > 300 && removed_lamp > 2 * glass, "the lantern stays by day without its halo ({glass} vs {removed_lamp})");
                let flame = |(r, g, b): (u8, u8, u8)| r > 230 && g > 180 && b < 140;
                let fire = on_c.count(lamp_zone, flame).saturating_sub(off_c.count(lamp_zone, flame));
                let cold = unlit.count(lamp_zone, flame).saturating_sub(bare.count(lamp_zone, flame));
                assert!(fire > 40 && cold < 10, "only the night lantern burns ({fire} vs {cold} amber pixels)");
            }
        }
    }

    // 3. Dual-screen lower console deck in Firefly: lantern & glow on the left of the desk vanish with Decorations Off.
    let on_deck = shot_theme(&tmp, &lib, &data, &stub, "second:game:gb:zelda:device=rgdsplus", "cabinet", "firefly", "dark", "1024x768", deco_on);
    let off_deck = shot_theme(&tmp, &lib, &data, &stub, "second:game:gb:zelda:device=rgdsplus", "cabinet", "firefly", "dark", "1024x768", deco_off);
    let desk_lamp_zone = (0, on_deck.h * 20 / 100, on_deck.w * 28 / 100, on_deck.h * 82 / 100);
    let removed_deck = diff_count(&on_deck, &off_deck, desk_lamp_zone);
    assert!(removed_deck > 400, "firefly lower deck: Decorations Off must remove lantern & glow (diff {removed_deck})");
}

/// A plain square in one colour, as a PNG a player might copy.
fn block_png(rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 16, 16);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let px: Vec<u8> = (0..256).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    enc.write_header().unwrap().write_image_data(&px).unwrap();
    out
}

/// The player's shelf props in one running pocket-ui: an empty folder read after the first picture leaves the wood and
/// tiles as they are; a picture put in shows, one replaced under its own name shows the new pixels and none of the old,
/// and one taken away leaves the shelf as it was. The room is made again only when the shelf looks different.
#[test]
fn a_shelf_prop_shows_until_it_goes_and_an_empty_folder_keeps_the_room() {
    use std::io::{BufRead, Write};
    let _guard = tempfile::tempdir().unwrap();
    let tmp = _guard.path().to_path_buf();
    let stub = wayland(&tmp);
    let lib = library(&tmp);
    let magenta = |(r, g, b): (u8, u8, u8)| r > 150 && b > 150 && g < 60;
    let cyan = |(r, g, b): (u8, u8, u8)| g > 150 && b > 150 && r < 60;
    for look in ["cabinet", "shelf"] {
        let data = history(&lib, &tmp, "new");
        let props = data.join("shelf-props");
        std::fs::create_dir_all(&props).unwrap();
        std::fs::write(
            data.join("settings.json"),
            serde_json::json!({ "theme": look, "appearance": "dark", "onboarded": true, "seasons": "off", "extras": {
                "window": false, "evening_tv_glow": false, "time_of_day_light": false, "decorations": false } }).to_string(),
        )
        .unwrap();
        let out = tmp.join(format!("props-{look}"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        if let Some(s) = &stub {
            cmd.env("WAYLAND_DISPLAY", &s.1);
        }
        let mut ui = cmd
            .args(["--snapshot", &format!("bench-room-props:snes:{look}:games:0"), out.to_str().unwrap()])
            .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_SNAPSHOT_SIZE", "1280x720")
            .env("POCKETUI_ES_SYSTEMS", lib.join("es_systems.cfg"))
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_ROOM_TIME", "15:00")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("run pocket-ui");
        let mut keys = ui.stdin.take().unwrap();
        let mut lines = std::io::BufReader::new(ui.stdout.take().unwrap()).lines();
        let mut step = 0;
        // The picture after `change` to the folder and another read, and how often the room was made again so far.
        let mut next = |change: &dyn Fn()| -> (usize, Shot) {
            if step > 0 {
                change();
                writeln!(keys, "read").unwrap();
            }
            let head = format!("bench-room-props step={step} rebuilds=");
            let line = lines.by_ref().map(|l| l.unwrap()).find(|l| l.starts_with(&head)).expect("the next picture");
            let mut reader = png::Decoder::new(std::fs::File::open(format!("{}-{step}.png", out.display())).unwrap()).read_info().unwrap();
            let mut px = vec![0; reader.output_buffer_size()];
            let info = reader.next_frame(&mut px).unwrap();
            step += 1;
            (line[head.len()..].trim().parse().unwrap(), Shot { w: info.width as i32, h: info.height as i32, px })
        };
        let seen = |s: &Shot| (s.count((0, 0, s.w, s.h), magenta), s.count((0, 0, s.w, s.h), cyan));
        let file = props.join("a.png");
        let (_, first) = next(&|| {});
        assert_eq!(seen(&first), (0, 0), "{look}: neither colour is in the room itself");
        let (made, empty) = next(&|| {});
        assert_eq!(made, 0, "{look}: an empty folder changes nothing, the room stays as made");
        assert!(empty.same_below_clock(&first), "{look}: and looks the same");
        let (made, shot) = next(&|| std::fs::write(&file, block_png([255, 0, 255])).unwrap());
        let (m, c) = seen(&shot);
        assert!(made == 1 && m > 50 && c == 0, "{look}: the picture put in stands on the shelf (rebuilds {made}, magenta {m}, cyan {c})");
        let (made, again) = next(&|| {});
        assert!(made == 1 && again.same_below_clock(&shot), "{look}: read again unchanged (rebuilds {made})");
        let (made, shot) = next(&|| std::fs::write(&file, block_png([0, 255, 255])).unwrap());
        let (m, c) = seen(&shot);
        assert!(made == 2 && m == 0 && c > 50, "{look}: replaced under its own name (rebuilds {made}, magenta {m}, cyan {c})");
        let (made, gone) = next(&|| std::fs::remove_file(&file).unwrap());
        assert_eq!((made, seen(&gone)), (3, (0, 0)), "{look}: taken away");
        assert!(gone.same_below_clock(&first), "{look}: the shelf is as it was before");
        drop(next);
        drop(keys);
        assert!(ui.wait().unwrap().success());
    }
}
