//! The Android games: apps the player calls games, on a shelf of their own, in the handheld view. One list, one file:
//! `android_games` in `launcher.json` (package → its name when it was marked; the Mobile view before 0.9.1 kept the same list),
//! marked on Settings › Games › Ports &
//! apps (`app_android_games.rs`), where they stand as the system `android`, the shelf "Ports & apps": one small file per game
//! in a folder of the view's own (`write_folder`), named in a gamelist with a case front made from the app's icon or banner
//! (`case_front`). In the handheld view an app Android files under games (ports, recompilations, store games) stands there by
//! itself (`Picks::on_shelf`) unless it plays other games (an emulator or a frontend, `plays_other_games`) or the player took
//! it off (`android_games_off` in the same file). See docs/ANDROID-MVP.md "Android apps".
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::pad::Button;

/// The system the Android games stand under (`media::is_digital`: a case without a cartridge).
pub const SYSTEM_ID: &str = "android";
/// The Mobile view's shelf of them, and what "Runs on" names: Android starts them.
pub const SYSTEM: &str = "Android";
/// The handheld view's shelf of them: ports and recompilations as Android apps, and every other game app.
pub const SHELF_NAME: &str = "Ports & apps";
/// The apps the player took off the handheld view's shelf, in `launcher.json`: a list of packages.
pub const OFF_KEY: &str = "android_games_off";
/// A game key of the Mobile view's Android shelf: never a document identity (those are `authority:documentId`).
pub const KEY_PREFIX: &str = "android-app:";
/// The handheld view's file of one Android game: `<package>.app`, holding the package.
pub const EXTENSION: &str = "app";
/// The handheld view's folder of them, under its data folder.
pub const FOLDER: &str = "android-games";
/// Who plays an Android game: Android itself, by the app's start (`emu_choice::Runner`'s emulator).
pub const EMULATOR: &str = "android-app";
/// What tests (and the Linux build in Android's profile) hand in for Android's list of apps, as `AppDrawer.list` writes it.
pub const APPS_ENV: &str = "POCKETUI_ANDROID_APPS";

/// Mobile launcher and player read the same retained file, with their own exact DTO.
pub fn load_preferences<T: serde::de::DeserializeOwned + Default>(data: &std::path::Path) -> T {
    crate::fsutil::read_json_or_backup(&data.join("launcher.json")).unwrap_or_default()
}

/// An app's icon, already muted (`mute`): 0xAARRGGBB.
#[derive(Clone, Debug, PartialEq)]
pub struct AppIcon {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// An icon file of `AppDrawer.writeIcon` (two big-endian ints, width and height, then ARGB pixels), muted. A file
/// that says something else is no icon.
pub fn read_icon(path: &str) -> Option<AppIcon> {
    let bytes = std::fs::read(path).ok()?;
    let int = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let (w, h) = (int(0)?, int(4)?);
    if w == 0 || h == 0 || w > 512 || h > 512 || bytes.len() != 8 + 4 * (w * h) as usize {
        return None;
    }
    let px = (0..(w * h) as usize).map(|i| int(8 + 4 * i).unwrap_or(0)).collect();
    Some(AppIcon { w, h, px: mute(px) })
}

/// Bright app colours, quietened for the shelf: four fifths grey (by brightness), a little less opaque.
pub fn mute(px: Vec<u32>) -> Vec<u32> {
    px.into_iter()
        .map(|p| {
            let a = p >> 24;
            let (r, g, b) = ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
            let y = (r * 299 + g * 587 + b * 114) / 1000;
            let grey = (y << 16) | (y << 8) | y;
            (a * 85 / 100) << 24 | crate::gfx::mix(p & 0xff_ffff, grey, 200)
        })
        .collect()
}

/// The app drawer's actual icon cell; shared with the host file-fault rule.
pub fn paint_app_icon(c: &mut crate::gfx::Canvas, text: &mut crate::text::Text, icon: Option<&AppIcon>, x: i32, y: i32, s: i32, color: u32) {
    if s<=0 { return; }
    let Some(icon)=icon else {
        // This is a fixed drawing cell, like a case spine: keep the whole word
        // inside it even with Large text or Android's independent font scale.
        let _fixed=crate::type_scale::fixed();
        let word=crate::i18n::tr("App");
        // Retro's two-pixel minimum grid makes its three letters wider than
        // a small icon even at requested size 1. The compact scalable face is
        // already used for narrow labels and keeps the complete word readable.
        let face=crate::text::Face::Narrow;
        let mut px=(s as u32/2).max(1);
        while px>1 && text.width(face,px,&word)>s-4 { px-=1; }
        let width=text.width(face,px,&word);
        text.draw(c,face,px,x+(s-width)/2,y+(s+px as i32)/2,color,&word);
        return;
    };
    for dy in 0..s {
        let sy = (dy as u32 * icon.h / s as u32) as usize;
        for dx in 0..s {
            let p = icon.px[sy * icon.w as usize + (dx as u32 * icon.w / s as u32) as usize];
            let a = (p >> 24) as u8;
            if a > 0 {
                c.blend(x + dx, y + dy, p & 0xff_ffff, a);
            }
        }
    }
}

/// An app Android lists with a start icon (`AppDrawer.list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub package: String,
    pub label: String,
    /// Android files it under games (`ApplicationInfo.CATEGORY_GAME`): a suggestion, nothing more.
    pub game: bool,
    /// Its icon as `AppDrawer.writeIcon` wrote it (raw ARGB), or "".
    pub icon: String,
}

/// The apps of `AppDrawer.list`'s answer, by name as a home screen orders them, each once.
pub fn parse(json: &str) -> Vec<App> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut apps: Vec<App> = items
        .iter()
        .filter_map(|v| {
            let package = v["package"].as_str().filter(|p| !p.is_empty())?.to_string();
            let label = v["label"].as_str().map(str::trim).filter(|l| !l.is_empty()).unwrap_or(&package).to_string();
            Some(App { package, label, game: v["game"].as_bool().unwrap_or(false), icon: v["icon"].as_str().unwrap_or_default().to_string() })
        })
        .collect();
    apps.sort_by_cached_key(|a| (a.label.to_lowercase(), a.package.clone()));
    apps.dedup_by(|a, b| a.package == b.package);
    apps
}

/// The marked apps of `launcher.json` (package → name). A file that is missing or broken marks none.
pub fn marked(launcher_json: &str) -> BTreeMap<String, String> {
    let v: serde_json::Value = serde_json::from_str(launcher_json).unwrap_or_default();
    v["android_games"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(p, l)| Some((p.clone(), l.as_str()?.to_string())).filter(|(p, _)| !p.is_empty()))
        .collect()
}

/// `launcher.json` with `marked` as its Android games; everything else in it stays as it is.
pub fn json_with_marked(launcher_json: &str, marked: &BTreeMap<String, String>) -> String {
    let mut v: serde_json::Value = serde_json::from_str(launcher_json).unwrap_or_default();
    if !v.is_object() {
        v = serde_json::json!({});
    }
    v["android_games"] = serde_json::to_value(marked).unwrap_or_default();
    serde_json::to_string(&v).unwrap_or_default()
}

/// The shelf's games: the marked apps Android still lists, by the name Android gives them now (before its first answer
/// as they were marked); an app that went keeps its mark for a reinstall but leaves the shelf. By name.
pub fn shelf(marked: &BTreeMap<String, String>, listed: Option<&[App]>) -> Vec<(String, String)> {
    let mut games: Vec<(String, String)> = match listed {
        Some(list) => list.iter().filter(|a| marked.contains_key(&a.package)).map(|a| (a.package.clone(), a.label.clone())).collect(),
        None => marked.iter().map(|(p, l)| (p.clone(), l.clone())).collect(),
    };
    games.sort_by_cached_key(|(p, l)| (l.to_lowercase(), p.clone()));
    games
}

/// Names of marked apps follow their app's (Android's list renames them); true when one changed.
pub fn follow_names(marked: &mut BTreeMap<String, String>, listed: &[App]) -> bool {
    let mut changed = false;
    for app in listed {
        if let Some(label) = marked.get_mut(&app.package).filter(|l| **l != app.label) {
            label.clone_from(&app.label);
            changed = true;
        }
    }
    changed
}

/// Apps that play other games: the emulators and frontends pocket-ui knows (the manifest's `<queries>` names each emulator
/// app it hands games to, `tests::every_emulator_the_manifest_names_plays_other_games`), the well-known others, any
/// "emulator" by its name, and pocket-ui itself (a QA build beside the player's). Android files many of them under games;
/// on the shelf they would stand as games. The player can still put one there by hand.
pub fn plays_other_games(package: &str, label: &str) -> bool {
    const PACKAGES: &[&str] = &[
        // The emulator apps of the manifest's <queries> (EmulatorIntents), and Shizuku and DraStic of the extras.
        "com.retroarch", "com.retroarch.aarch64", "com.retroarch.ra32", "xyz.aethersx2.android", "xyz.aethersx2.tturnip", "xyz.aethersx2.cturnip",
        "xyz.nethersx2.android", "org.dolphinemu.dolphinemu", "org.ppsspp.ppsspp", "org.ppsspp.ppssppgold", "com.github.stenzek.duckstation",
        "io.github.lime3ds.android", "org.azahar_emu.azahar", "io.github.azaharplus.android", "com.armsx2", "come.nanodata.armsx2", "com.armsx2.nightly",
        "com.rfandango.haku_x", "info.cemu.cemu", "info.cemu.Cemu", "moe.shizuku.privileged.api", "com.dsemu.drastic",
        "me.magnum.melondualds", "me.magnum.melondualds.nightly", "me.magnum.melondualds.playstore",
        "io.github.gopher64.gopher64", "com.joeysretro.joey64",
        "org.mupen64plusae.v3.fzurita.pro", "org.mupen64plusae.v3.fzurita", "org.mupen64plusae.v3.alpha",
        // Other emulators and frontends players have on handhelds.
        "com.magneticchen.daijishou", "org.es_de.frontend", "org.pegasus_frontend.android", "com.swordfish.lemuroid",
        "com.flycast.emulator", "io.recompiled.redream", "me.magnum.melonds", "org.vita3k.emulator", "org.scummvm.scummvm",
        "com.epsxe.epsxe", "com.emulator.fpse", "com.winlator", "org.citra.citra_emu", "org.citra.emu",
    ];
    // By vendor: their Pro and other editions too, and the players of other games' files and streams (the RG556's own list,
    // device check 06.12.: M64Plus FZ Pro, Moonlight and Yaba Sanshiro 2 Pro stood there as games).
    const PREFIXES: &[&str] = &[
        "com.explusalpha.", "com.seleuco.mame4droid", "com.retroarch.", "org.citra.", "xyz.pocketui.", "org.mupen64plusae.", "org.devmiyax.",
        "com.limelight", "com.fishstix.dosbox", "org.easyrpg.", "org.openbor.", "psplay.", "com.github.stenzek.", "org.dolphinemu.", "org.ppsspp.",
        "me.magnum.melonds", "me.magnum.melondualds", "io.github.gopher64.", "com.joeysretro.", "com.flycast.", "io.recompiled.", "org.scummvm.", "com.swordfish.lemuroid", "info.cemu.",
    ];
    let lower = package.to_ascii_lowercase();
    PACKAGES.iter().any(|p| p.eq_ignore_ascii_case(package))
        || PREFIXES.iter().any(|p| lower.starts_with(p))
        || lower.split(['.', '_']).any(|part| part == "emu" || part.ends_with("emu") || part.starts_with("emu") || part.contains("emulator"))
        || label.to_lowercase().contains("emulator")
}

/// An app that stands on the handheld view's shelf by itself: Android files it under games and it plays no other games.
pub fn game_by_itself(app: &App) -> bool {
    app.game && !plays_other_games(&app.package, &app.label)
}

/// What the player chose for the handheld view's shelf, in `launcher.json`: the apps put there by hand (`android_games`, the
/// Mobile view's marks as well) and the apps taken off it (`android_games_off`, only this view's).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picks {
    pub marked: BTreeMap<String, String>,
    pub off: BTreeSet<String>,
}

impl Picks {
    /// The choices of `launcher.json`; a file that is missing or broken has none.
    pub fn read(launcher_json: &str) -> Picks {
        let v: serde_json::Value = serde_json::from_str(launcher_json).unwrap_or_default();
        let off = v[OFF_KEY].as_array().into_iter().flatten().filter_map(|p| p.as_str().filter(|p| !p.is_empty()).map(str::to_string)).collect();
        Picks { marked: marked(launcher_json), off }
    }

    /// `launcher.json` with these choices; everything else in it stays as it is.
    pub fn json_with(&self, launcher_json: &str) -> String {
        let mut v: serde_json::Value = serde_json::from_str(&json_with_marked(launcher_json, &self.marked)).unwrap_or_default();
        v[OFF_KEY] = serde_json::to_value(&self.off).unwrap_or_default();
        serde_json::to_string(&v).unwrap_or_default()
    }

    /// Whether `app` stands on the shelf: put there by hand, or a game by itself, and not taken off.
    pub fn on_shelf(&self, app: &App) -> bool {
        !self.off.contains(&app.package) && (self.marked.contains_key(&app.package) || game_by_itself(app))
    }

    /// A on the app's row: off the shelf when it is on it, else onto it. True when it is on the shelf now.
    pub fn toggle(&mut self, app: &App) -> bool {
        if self.on_shelf(app) {
            self.marked.remove(&app.package);
            if game_by_itself(app) {
                self.off.insert(app.package.clone());
            }
            false
        } else {
            self.off.remove(&app.package);
            if !game_by_itself(app) {
                self.marked.insert(app.package.clone(), app.label.clone());
            }
            true
        }
    }
}

/// The handheld view's shelf: the apps Android lists that stand on it (`Picks::on_shelf`), by the name Android gives them,
/// by name. An app that went keeps its choice for a reinstall but leaves the shelf.
pub fn handheld_shelf(picks: &Picks, listed: &[App]) -> Vec<(String, String)> {
    let mut games: Vec<(String, String)> = listed.iter().filter(|a| picks.on_shelf(a)).map(|a| (a.package.clone(), a.label.clone())).collect();
    games.sort_by_cached_key(|(p, l)| (l.to_lowercase(), p.clone()));
    games
}

/// The side of a case front `case_front` makes, in pixels: the jewel case's square front, sharp on a 1080-line screen.
pub const FRONT: u32 = 512;

/// A case front for an app (no box art of its own, none fetched: no account anywhere): its icon (or a TV app's banner) as
/// Android drew it (`AppDrawer.cover`, premultiplied RGBA), standing on a ground of its own main colour, darker to the
/// bottom, softly lit behind the art, with a soft shadow under it. A banner spans the front with rounded corners; an icon
/// takes 56 % of it; both a little above the middle. `FRONT` square, as 0RGB. (an empty label strip and
/// diagonal bands read as a caption that failed to load.)
pub fn case_front(w: u32, h: u32, rgba: &[u8]) -> Option<crate::image::Image> {
    if w == 0 || h == 0 || rgba.len() != (w * h * 4) as usize {
        return None;
    }
    let side = FRONT as i64;
    // The ground: the art's main colour (bright, coloured pixels count more), deepened so the art stands out.
    let (mut sum, mut weight) = ([0u64; 3], 0u64);
    for p in rgba.chunks_exact(4) {
        let a = p[3] as u64;
        if a < 128 {
            continue;
        }
        let (r, g, b) = (p[0] as u64 * 255 / a, p[1] as u64 * 255 / a, p[2] as u64 * 255 / a);
        let sat = r.max(g).max(b) - r.min(g).min(b);
        let wgt = 1 + sat * 4;
        sum[0] += r * wgt;
        sum[1] += g * wgt;
        sum[2] += b * wgt;
        weight += wgt;
    }
    let main = if weight == 0 { 0x40_4858 } else { ((sum[0] / weight) as u32) << 16 | ((sum[1] / weight) as u32) << 8 | (sum[2] / weight) as u32 };
    let top = crate::gfx::mix(main, 0x10_1218, 120);
    let bottom = crate::gfx::mix(main, 0x08_090c, 200);
    let mut px = vec![0u32; (side * side) as usize];
    // A soft light behind the art: its colour, brighter, fading out over two fifths of the front.
    let (lx, ly, reach) = (side / 2, side * 44 / 100, side * 2 / 5);
    let light = crate::gfx::mix(main, 0xff_ffff, 60);
    for y in 0..side {
        let row = crate::gfx::mix(top, bottom, (y * 255 / side) as u32);
        for x in 0..side {
            let d = (((x - lx).pow(2) + (y - ly).pow(2)) as f64).sqrt() as i64;
            let glow = if d < reach { ((reach - d) * 70 / reach) as u32 } else { 0 };
            px[(y * side + x) as usize] = crate::gfx::mix(row, light, glow);
        }
    }
    let strip = side;
    // Where the art stands: a banner (wider than tall) across the front with a margin, anything else in a box of 56 %;
    // either way fitted whole into its box above the strip (a tall picture went past the front).
    let banner = w * 10 >= h * 14;
    let (bw, bh) = if banner { (side * 88 / 100, strip - 16) } else { (side * 56 / 100, side * 56 / 100) };
    let (aw, ah) = if bw * h as i64 <= bh * w as i64 { (bw, (bw * h as i64 / w as i64).max(1)) } else { ((bh * w as i64 / h as i64).max(1), bh) };
    let (ax, ay) = ((side - aw) / 2, ((strip - ah) * 44 / 100).max(4));
    // A banner's corners are rounded as an icon's are (the review saw it pasted on); an icon keeps its own shape.
    // Under two pixels nothing is rounded (a one-pixel-high banner made the corner's bounds cross).
    let radius = if banner { aw.min(ah) / 10 } else { 0 };
    let radius = if radius >= 2 { radius } else { 0 };
    let inside = |x: i64, y: i64| -> bool {
        if radius == 0 {
            return true;
        }
        let cx = x.clamp(radius, aw - 1 - radius);
        let cy = y.clamp(radius, ah - 1 - radius);
        (x - cx).pow(2) + (y - cy).pow(2) <= radius * radius
    };
    // A soft shadow under it, down and to the right: the art's own shape, blurred by distance.
    let alpha_at = |x: i64, y: i64| -> u32 {
        if x < 0 || y < 0 || x >= aw || y >= ah {
            return 0;
        }
        if !inside(x, y) {
            return 0;
        }
        let (sx, sy) = ((x * w as i64 / aw) as usize, (y * h as i64 / ah) as usize);
        rgba[(sy * w as usize + sx) * 4 + 3] as u32
    };
    let (off, blur) = (side / 64, side / 48);
    for y in (ay - blur).max(0)..(ay + ah + off + blur).min(side) {
        for x in (ax - blur).max(0)..(ax + aw + off + blur).min(side) {
            let mut a = 0;
            for (dx, dy) in [(0, 0), (-blur, 0), (blur, 0), (0, -blur), (0, blur)] {
                a += alpha_at(x - ax - off + dx, y - ay - off + dy);
            }
            let a = a / 5 * 110 / 255;
            if a > 0 {
                let p = &mut px[(y * side + x) as usize];
                *p = crate::gfx::mix(*p, 0, a);
            }
        }
    }
    // The art, scaled with the average of the pixels each one covers (premultiplied, so edges stay clean).
    for y in 0..ah {
        let (y0, y1) = ((y * h as i64 / ah) as usize, (((y + 1) * h as i64 / ah) as usize).max((y * h as i64 / ah) as usize + 1).min(h as usize));
        for x in 0..aw {
            if !inside(x, y) {
                continue;
            }
            let (x0, x1) = ((x * w as i64 / aw) as usize, (((x + 1) * w as i64 / aw) as usize).max((x * w as i64 / aw) as usize + 1).min(w as usize));
            let (mut c, mut n) = ([0u32; 4], 0u32);
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w as usize + sx) * 4;
                    for k in 0..4 {
                        c[k] += rgba[i + k] as u32;
                    }
                    n += 1;
                }
            }
            let [r, g, b, a] = c.map(|v| v / n.max(1));
            if a == 0 {
                continue;
            }
            let p = &mut px[((ay + y) * side + ax + x) as usize];
            let under = *p;
            let blend = |s: u32, d: u32| (s + d * (255 - a) / 255).min(255);
            *p = blend(r, (under >> 16) & 0xff) << 16 | blend(g, (under >> 8) & 0xff) << 8 | blend(b, under & 0xff);
        }
    }
    Some(crate::image::Image { w: FRONT, h: FRONT, px })
}

/// `case_front` of the PNG Android drew for an app (`AppDrawer.cover` at `art`), written as the cover at `cover` when the
/// art is newer than it (or it is missing). True when a cover was written.
pub fn write_case_front(art: &Path, cover: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let Some(art_at) = modified(art) else { return false };
    if modified(cover).is_some_and(|c| c >= art_at) {
        return false;
    }
    let Some(front) = crate::bezel::load_png_rgba(art).and_then(|(w, h, rgba)| case_front(w, h, &rgba)) else {
        // A damaged drawing (cut short as it was written) goes, so Android draws it again next time (`AppDrawer.cover`
        // keeps a file newer than the app).
        let _ = std::fs::remove_file(art);
        return false;
    };
    let rgb: Vec<u8> = front.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    let mut png = Vec::new();
    let mut enc = png::Encoder::new(&mut png, front.w, front.h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    if enc.write_header().and_then(|mut w| w.write_image_data(&rgb)).is_err() {
        return false;
    }
    cover.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && crate::fsutil::write_atomic(cover, &png).is_ok()
}

/// Where Android draws an app's art for its case front (`AppDrawer.cover`): beside the cover, never named in a gamelist.
pub fn art_path(dir: &Path, package: &str) -> PathBuf {
    dir.join("covers").join(format!("{package}.art.png"))
}

/// The app an Android game's file starts (`<package>.app` of `FOLDER`); None for every other file.
pub fn package_of(path: &Path) -> Option<String> {
    if path.extension().and_then(|e| e.to_str()) != Some(EXTENSION) {
        return None;
    }
    path.file_stem().and_then(|s| s.to_str()).filter(|p| !p.is_empty()).map(str::to_string)
}

/// Where an app's cover is in the folder (`covers/<package>.png`, the app's banner or its icon).
pub fn cover_path(dir: &Path, package: &str) -> PathBuf {
    dir.join("covers").join(format!("{package}.png"))
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The handheld view's folder for `games` (package, name): a file per game, holding its package, and a gamelist that names
/// them and points at their cover where there is one. Files of games that left the shelf go; the covers stay for a return.
/// True when anything in it changed (the library is read again then).
pub fn write_folder(dir: &Path, games: &[(String, String)]) -> std::io::Result<bool> {
    std::fs::create_dir_all(dir)?;
    let mut changed = false;
    for entry in std::fs::read_dir(dir)?.flatten() {
        let path = entry.path();
        if package_of(&path).is_some_and(|p| !games.iter().any(|(g, _)| *g == p)) {
            std::fs::remove_file(&path)?;
            changed = true;
        }
    }
    let mut list = String::from("<?xml version=\"1.0\"?>\n<gameList>\n");
    for (package, name) in games {
        let file = dir.join(format!("{package}.{EXTENSION}"));
        if std::fs::read(&file).ok().as_deref() != Some(package.as_bytes()) {
            crate::fsutil::write_atomic(&file, package.as_bytes())?;
            changed = true;
        }
        list.push_str(&format!("  <game><path>./{}.{EXTENSION}</path><name>{}</name>", xml(package), xml(name)));
        if cover_path(dir, package).is_file() {
            list.push_str(&format!("<image>./covers/{}.png</image>", xml(package)));
        }
        list.push_str("</game>\n");
    }
    list.push_str("</gameList>\n");
    let gamelist = dir.join("gamelist.xml");
    if std::fs::read_to_string(&gamelist).ok().as_deref() != Some(list.as_str()) {
        crate::fsutil::write_atomic(&gamelist, list.as_bytes())?;
        changed = true;
    }
    Ok(changed)
}

/// The system's entry in the handheld view's es_systems.cfg: its folder, our files only, the shelf "Ports & apps". A game's
/// start is the app's (`App::queue_launch` hands it to Android), so no command runs.
pub fn es_entry(dir: &Path) -> String {
    format!(
        "  <system><name>{SYSTEM_ID}</name><fullname>{}</fullname><path>{}</path><extension>.{EXTENSION}</extension><command>true</command></system>\n",
        xml(SHELF_NAME),
        xml(&dir.to_string_lossy())
    )
}

/// `es_systems` (a whole es_systems.cfg) with the Android games' system in it, once.
pub fn with_es_entry(es_systems: &str, dir: &Path) -> String {
    if es_systems.contains(&format!("<name>{SYSTEM_ID}</name>")) {
        return es_systems.to_string();
    }
    match es_systems.rfind("</systemList>") {
        Some(at) => format!("{}{}{}", &es_systems[..at], es_entry(dir), &es_systems[at..]),
        None => es_systems.to_string(),
    }
}

// ---- the handheld view's page ------------------------------------------------------------------------------------

/// What A did on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Close,
    /// The app at this row went onto the shelf (true) or off it.
    Marked(usize, bool),
}

/// Settings › Games › Ports & apps: every app Android lists, A puts one on the shelf or takes it off.
#[derive(Debug, Default)]
pub struct Page {
    /// None until Android answered (or could not).
    pub apps: Option<Vec<App>>,
    pub sel: usize,
}

impl Page {
    pub fn new(apps: Option<Vec<App>>) -> Page {
        Page { apps, sel: 0 }
    }

    pub fn len(&self) -> usize {
        self.apps.as_ref().map_or(0, Vec::len)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn selected(&self) -> Option<&App> {
        self.apps.as_ref()?.get(self.sel)
    }

    /// Up/Down move (round the ends), A puts the selected app on the shelf or takes it off (`Picks::toggle`), B (`cancel`)
    /// closes.
    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button, picks: &mut Picks) -> Action {
        let n = self.len();
        match b {
            b if b == cancel => Action::Close,
            Button::Up if n > 0 => {
                self.sel = (self.sel + n - 1) % n;
                Action::Nothing
            }
            Button::Down if n > 0 => {
                self.sel = (self.sel + 1) % n;
                Action::Nothing
            }
            b if b == confirm => {
                let Some(app) = self.selected().cloned() else { return Action::Nothing };
                Action::Marked(self.sel, picks.toggle(&app))
            }
            _ => Action::Nothing,
        }
    }

    /// The row's value: on the shelf, or a game that stood there by itself and the player took off.
    pub fn note(app: &App, picks: &Picks) -> &'static str {
        if picks.on_shelf(app) {
            "On the shelf"
        } else if game_by_itself(app) {
            "Taken off"
        } else {
            ""
        }
    }

    /// The line over the list: how apps get on the shelf, and that none is there yet; or why there is no list.
    pub fn line(&self, picks: &Picks) -> &'static str {
        match &self.apps {
            None => "Reading your apps…",
            Some(a) if a.is_empty() => "Android lists no other apps with a start icon. Install a game from your app store, then open this page again.",
            Some(a) if !a.iter().any(|app| picks.on_shelf(app)) => "Nothing on the shelf yet. Press A on an app to put it on the shelf.",
            Some(_) => "Installed games appear on the shelf by themselves. Press A to put an app on the shelf or take it off.",
        }
    }

    /// The hint for A; None when A does nothing.
    pub fn a_hint(&self, picks: &Picks) -> Option<&'static str> {
        let app = self.selected()?;
        Some(if picks.on_shelf(app) { "Take off the shelf" } else { "Put on the shelf" })
    }
}

/// What the shelf says when Android didn't start a game's app (it went since Android last listed it).
pub fn not_started(name: &str) -> String {
    format!("{name} didn't start. Android couldn't open the app. It may have been removed.")
}

/// The Settings row's value: how many games are on the shelf.
pub fn count(n: usize) -> String {
    match n {
        0 => "None".into(),
        1 => "1 game".into(),
        n => format!("{n} games"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn apps() -> Vec<App> {
        parse(r#"[{"package":"com.b.racer","label":"Racer","game":true,"icon":""},{"package":"org.mail","label":"Mail","game":false,"icon":"/x.argb"},
                  {"package":"com.a.puzzle","label":" ","game":false},{"package":"org.mail","label":"Mail twice"},{"label":"no package"}]"#)
    }

    #[test]
    fn android_s_list_by_name_each_app_once() {
        let a = apps();
        assert_eq!(a.iter().map(|a| a.package.as_str()).collect::<Vec<_>>(), ["com.a.puzzle", "org.mail", "com.b.racer"], "{a:?}");
        assert_eq!(a[0].label, "com.a.puzzle", "no name: the package");
        assert!(a[2].game && !a[1].game);
        assert_eq!(a[1].icon, "/x.argb");
        assert!(parse("not json").is_empty() && parse("{}").is_empty());
    }

    #[test]
    fn the_mark_is_launcher_json_s_and_the_rest_of_it_stays() {
        let json = r#"{"light":true,"plays_with":{"psp":"org.ppsspp.ppsspp"},"android_games":{"com.b.racer":"Racer"}}"#;
        let mut m = marked(json);
        assert_eq!(m.get("com.b.racer").map(String::as_str), Some("Racer"));
        m.insert("com.a.puzzle".into(), "Puzzle".into());
        let out = json_with_marked(json, &m);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["light"], true);
        assert_eq!(v["plays_with"]["psp"], "org.ppsspp.ppsspp");
        assert_eq!(marked(&out).len(), 2);
        assert!(marked("").is_empty() && marked("[1]").is_empty() && marked(r#"{"android_games":7}"#).is_empty(), "broken: none marked");
        assert_eq!(marked(&json_with_marked("broken", &m)).len(), 2, "a broken file is made anew");
    }

    #[test]
    fn the_shelf_has_the_marked_apps_android_still_lists_by_their_names_now() {
        let mut m = BTreeMap::from([("com.b.racer".to_string(), "Old racer".to_string()), ("gone.app".to_string(), "Gone".to_string())]);
        assert_eq!(shelf(&m, None), [("gone.app".to_string(), "Gone".to_string()), ("com.b.racer".to_string(), "Old racer".to_string())], "before Android answered: as marked");
        let a = apps();
        assert_eq!(shelf(&m, Some(&a)), [("com.b.racer".to_string(), "Racer".to_string())]);
        assert!(follow_names(&mut m, &a) && m["com.b.racer"] == "Racer" && m.contains_key("gone.app"), "renamed; the gone app keeps its mark");
        assert!(!follow_names(&mut m, &a));
    }

    #[test]
    fn the_folder_holds_a_file_per_game_and_a_gamelist_naming_them() {
        let dir = TestDir::new("android-games-folder");
        let folder = dir.join(FOLDER);
        let games = vec![("com.b.racer".to_string(), "Racer & Co <3>".to_string()), ("com.a.puzzle".to_string(), "Puzzle".to_string())];
        std::fs::create_dir_all(folder.join("covers")).unwrap();
        std::fs::write(cover_path(&folder, "com.b.racer"), b"png").unwrap();
        assert!(write_folder(&folder, &games).unwrap());
        assert!(!write_folder(&folder, &games).unwrap(), "the same games: nothing written");
        assert_eq!(std::fs::read_to_string(folder.join("com.b.racer.app")).unwrap(), "com.b.racer", "not empty: an empty file is a broken copy");
        let entries = crate::gamelist::parse(&std::fs::read_to_string(folder.join("gamelist.xml")).unwrap(), &folder);
        let racer = entries.iter().find(|e| e.path == folder.join("com.b.racer.app")).expect("named in the gamelist");
        assert_eq!(racer.name, "Racer & Co <3>");
        assert!(write_folder(&folder, &games[1..]).unwrap());
        assert!(!folder.join("com.b.racer.app").exists() && cover_path(&folder, "com.b.racer").exists(), "off the shelf: its file goes, the cover stays");
        assert_eq!(package_of(&folder.join("com.a.puzzle.app")).as_deref(), Some("com.a.puzzle"));
        assert_eq!(package_of(&folder.join("gamelist.xml")), None);
    }

    #[test]
    fn es_systems_gets_the_android_system_once() {
        let es = "<?xml version=\"1.0\"?>\n<systemList>\n  <system><name>gba</name></system>\n</systemList>\n";
        let dir = Path::new("/data/handheld/android-games");
        let with = with_es_entry(es, dir);
        assert!(with.contains("<name>android</name>") && with.contains("<path>/data/handheld/android-games</path>") && with.ends_with("</systemList>\n"));
        assert!(with.contains("<fullname>Ports &amp; apps</fullname>"), "the shelf's name: {with}");
        assert_eq!(with_es_entry(&with, dir), with);
        let tmp = TestDir::new("android-games-es");
        std::fs::write(tmp.join("es_systems.cfg"), &with).unwrap();
        let systems = crate::library::all_systems(&tmp.join("es_systems.cfg")).unwrap();
        assert!(systems.iter().any(|s| s.id == SYSTEM_ID && s.path == dir && s.name == SHELF_NAME), "the library reads it: {systems:?}");
    }

    #[test]
    fn a_takes_an_app_off_or_puts_it_on_b_closes_and_every_state_says_something() {
        // Racer: Android files it under games, so it stands there by itself; Mail and Puzzle don't.
        let mut m = Picks::default();
        let mut p = Page::new(Some(apps()));
        assert_eq!(p.line(&m), "Installed games appear on the shelf by themselves. Press A to put an app on the shelf or take it off.");
        p.press(Button::Up, A, B, &mut m);
        assert_eq!(p.selected().unwrap().package, "com.b.racer", "Up from the first row: the last");
        assert_eq!((Page::note(p.selected().unwrap(), &m), p.a_hint(&m)), ("On the shelf", Some("Take off the shelf")), "a game: on the shelf by itself");
        assert_eq!(p.press(A, A, B, &mut m), Action::Marked(2, false));
        assert!(m.off.contains("com.b.racer") && m.marked.is_empty(), "taken off: remembered as off, not as a mark: {m:?}");
        assert_eq!((Page::note(p.selected().unwrap(), &m), p.a_hint(&m)), ("Taken off", Some("Put on the shelf")));
        assert_eq!(p.line(&m), "Nothing on the shelf yet. Press A on an app to put it on the shelf.");
        assert_eq!(p.press(A, A, B, &mut m), Action::Marked(2, true));
        assert_eq!(m, Picks::default(), "back on: nothing to remember");
        p.press(Button::Down, A, B, &mut m);
        assert_eq!((p.selected().unwrap().package.as_str(), Page::note(p.selected().unwrap(), &m)), ("com.a.puzzle", ""));
        assert_eq!(p.press(A, A, B, &mut m), Action::Marked(0, true));
        assert_eq!(m.marked.get("com.a.puzzle").map(String::as_str), Some("com.a.puzzle"), "an app put there by hand is a mark");
        assert_eq!(p.press(A, A, B, &mut m), Action::Marked(0, false));
        assert!(m.marked.is_empty() && m.off.is_empty(), "{m:?}");
        assert_eq!(p.press(B, A, B, &mut m), Action::Close);
        let mut none = Page::new(Some(Vec::new()));
        assert_eq!((none.press(A, A, B, &mut m), none.press(Button::Down, A, B, &mut m), none.a_hint(&m)), (Action::Nothing, Action::Nothing, None));
        assert!(none.line(&m).contains("app store"));
        assert!(!Page::new(None).line(&m).is_empty());
        assert_eq!((count(0), count(1), count(3)), ("None".to_string(), "1 game".to_string(), "3 games".to_string()));
    }

    #[test]
    fn game_apps_stand_on_the_shelf_by_themselves_but_no_emulator_and_none_taken_off() {
        let listed = parse(
            r#"[{"package":"com.harbour.port","label":"Harbour Port","game":true},{"package":"com.retroarch.aarch64","label":"RetroArch","game":true},
                {"package":"org.ppsspp.ppsspp","label":"PPSSPP","game":true},{"package":"com.explusalpha.GbaEmu","label":"GBA.emu","game":true},
                {"package":"com.example.dsemu","label":"Some DS","game":true},{"package":"org.other.player","label":"Neo Emulator Deluxe","game":true},
                {"package":"xyz.pocketui.app.qa","label":"pocket-ui QA","game":true},{"package":"org.mail","label":"Mail"},
                {"package":"com.store.racer","label":"Racer","game":true}]"#,
        );
        let mut picks = Picks::default();
        assert_eq!(handheld_shelf(&picks, &listed), [("com.harbour.port".to_string(), "Harbour Port".to_string()), ("com.store.racer".to_string(), "Racer".to_string())]);
        picks.off.insert("com.store.racer".into());
        picks.marked.insert("org.ppsspp.ppsspp".into(), "PPSSPP".into());
        picks.marked.insert("gone.app".into(), "Gone".into());
        let names: Vec<String> = handheld_shelf(&picks, &listed).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["Harbour Port", "PPSSPP"], "taken off: gone; an emulator put there by hand stands; an app that went doesn't");
        assert!(!plays_other_games("com.example.tower", "Tower Quest") && !plays_other_games("com.premium.game", "Premium Golf"));
        // The RG556's list (device check 06.12.): emulators, a streaming app and engines are no games of the shelf; the ports
        // and store games are.
        for p in ["org.mupen64plusae.v3.fzurita.pro", "org.mupen64plusae.v3.fzurita", "org.mupen64plusae.v3.alpha",
                  "io.github.gopher64.gopher64", "com.joeysretro.joey64", "com.limelight", "org.devmiyax.yabasanshioro2.pro",
                  "com.PceEmu", "com.joyemu.fbaapp", "com.fishstix.dosbox", "org.easyrpg.player", "org.openbor.engine",
                  "psplay.grill.com", "org.dolphinemu.mmjr", "com.dsemu.drastic"] {
            assert!(plays_other_games(p, ""), "{p}");
        }
        assert!(!plays_other_games("com.aspyr.swkotorii", "KOTOR II"));
    }

    #[test]
    fn every_emulator_the_manifest_names_plays_other_games() {
        let manifest = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/android/AndroidManifest.xml")).unwrap();
        let queries = &manifest[manifest.find("<queries>").unwrap()..manifest.find("</queries>").unwrap()];
        let packages: Vec<&str> = queries.split("<package android:name=\"").skip(1).filter_map(|p| p.split('"').next()).collect();
        assert!(packages.len() > 10, "{packages:?}");
        for p in packages {
            assert!(plays_other_games(p, ""), "{p} is an emulator app pocket-ui hands games to: no game of the shelf");
        }
    }

    #[test]
    fn the_choices_are_launcher_json_s_and_the_rest_of_it_stays() {
        let json = r#"{"light":true,"android_games":{"com.a.puzzle":"Puzzle"},"android_games_off":["com.b.racer",7,""]}"#;
        let mut picks = Picks::read(json);
        assert_eq!((picks.marked.len(), picks.off.iter().map(String::as_str).collect::<Vec<_>>()), (1, vec!["com.b.racer"]));
        picks.off.insert("com.c.other".into());
        let out = picks.json_with(json);
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["light"], true);
        assert_eq!(Picks::read(&out), picks);
        assert_eq!(Picks::read("broken"), Picks::default());
        assert_eq!(Picks::read(&picks.json_with("broken")), picks, "a broken file is made anew");
    }

    #[test]
    fn a_case_front_has_the_art_on_a_ground_of_its_colour_and_a_banner_across_it() {
        // A red 4x4 icon with clear corners, as Android draws a round icon.
        let mut icon = vec![0u8; 4 * 4 * 4];
        for (i, p) in icon.chunks_exact_mut(4).enumerate() {
            if ![0, 3, 12, 15].contains(&i) {
                p.copy_from_slice(&[220, 30, 30, 255]);
            }
        }
        let front = case_front(4, 4, &icon).unwrap();
        assert_eq!((front.w, front.h), (FRONT, FRONT));
        let at = |x: u32, y: u32| front.px[(y * FRONT + x) as usize];
        let rgb = |p: u32| ((p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff);
        let (r, g, b) = rgb(at(FRONT / 2, FRONT * 40 / 100));
        assert!(r > 200 && g < 60 && b < 60, "the icon in the middle: {r} {g} {b}");
        let (gr, gg, gb) = rgb(at(4, 4));
        assert!(gr > gg && gr > gb && gr < 200, "the ground is the icon's red, deeper: {gr} {gg} {gb}");
        assert_ne!(at(FRONT / 2, 4), at(FRONT / 2, FRONT * 80 / 100), "darker to the bottom");
        // A banner (16:9) spans the front.
        let banner = vec![[30u8, 200, 30, 255]; 16 * 9].concat();
        let front = case_front(16, 9, &banner).unwrap();
        let p = front.px[(FRONT * 40 / 100 * FRONT + FRONT / 12) as usize];
        assert!((p >> 8) & 0xff > 180, "a banner reaches near the edge: {p:06x}");
        assert!(case_front(0, 4, &[]).is_none() && case_front(4, 4, &icon[..8]).is_none());
        // Every shape fits whole: tall, wide, thin, one pixel (a 128x512 picture went past the front).
        for (w, h) in [(128u32, 512u32), (512, 128), (1, 1), (1, 300), (300, 1), (13, 7), (7, 13), (640, 360)] {
            let art = vec![[90u8, 90, 200, 255]; (w * h) as usize].concat();
            let front = case_front(w, h, &art).unwrap_or_else(|| panic!("{w}x{h}"));
            assert_eq!(front.px.len(), (FRONT * FRONT) as usize, "{w}x{h}");
        }
    }

    #[test]
    fn the_case_front_is_written_once_per_drawing_of_the_art() {
        let dir = TestDir::new("android-case-front");
        let (art, cover) = (art_path(&dir.join(FOLDER), "com.b.racer"), cover_path(&dir.join(FOLDER), "com.b.racer"));
        assert!(!write_case_front(&art, &cover), "no art yet: no cover");
        std::fs::create_dir_all(art.parent().unwrap()).unwrap();
        let mut png = Vec::new();
        let mut enc = png::Encoder::new(&mut png, 2, 2);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(&[200, 40, 40, 255].repeat(4)).unwrap();
        std::fs::write(&art, png).unwrap();
        assert!(write_case_front(&art, &cover));
        assert_eq!(crate::image::png_size(&cover), Some((FRONT, FRONT)));
        assert!(!write_case_front(&art, &cover), "the art unchanged: not again");
        std::fs::write(&art, b"broken").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&art).unwrap().set_modified(later).unwrap();
        assert!(!write_case_front(&art, &cover) && crate::image::png_size(&cover).is_some(), "broken art: the cover there stays");
        assert!(!art.exists(), "broken art goes, so Android draws it again");
        assert_ne!(art.file_name(), cover.file_name());
    }

    /// Review pictures, by hand: `POCKETUI_CASE_FRONTS=<folder> cargo test --lib -- --ignored case_fronts_of_a_folder` makes
    /// the case front of every `covers/<package>.art.png` in the folder, as the handheld view does (`write_case_front`).
    #[test]
    #[ignore]
    fn case_fronts_of_a_folder() {
        let Some(dir) = std::env::var_os("POCKETUI_CASE_FRONTS").map(PathBuf::from) else { return };
        for entry in std::fs::read_dir(dir.join("covers")).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(package) = name.strip_suffix(".art.png") {
                println!("{package}: {}", write_case_front(&entry.path(), &cover_path(&dir, package)));
            }
        }
    }

    #[test]
    fn file_source_rule_android_app_icons() {
        let d=crate::testutil::TestDir::new("android-icon-file-rule");
        let path=d.join("app-icon");
        let seed=[1u32.to_be_bytes(),1u32.to_be_bytes(),0xffffffffu32.to_be_bytes()].concat();
        for (label,bytes) in crate::file_faults::faults(&seed) {
            let _=std::fs::remove_file(&path);
            if let Some(bytes)=bytes { std::fs::write(&path,bytes).unwrap(); }
            let got=read_icon(path.to_str().unwrap());
            if label=="valid" { assert_eq!(got,Some(AppIcon{w:1,h:1,px:vec![0xd8ffffff]})); }
            if let Some(icon)=got { assert!((1..=512).contains(&icon.w)); assert!((1..=512).contains(&icon.h)); assert_eq!(icon.px.len(),(icon.w*icon.h)as usize); }
        }
    }

}
