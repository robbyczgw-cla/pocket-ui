//! The start view of a game: its own cover large and centred on black, its title and a quiet "Starting…" under it;
//! without a cover the title alone. Android's player shows it until the game's first picture
//! (android/player/src/player_video.rs, `Opening`), and the Handheld view fades into the same view while the player's
//! window opens over it (`Bridge`), so the hand-over between the two windows shows one calm picture and never a plain
//! placeholder case.

use crate::gfx::Canvas;
use crate::image::Image;
use crate::text::Text;
use std::path::{Path, PathBuf};

/// Only a confirmed player or external app can leave a game for Android to recover
/// after process death. The path is the shelf's original, even for a staged document.
pub fn record_playing(data: &Path, system: &str, path: &Path, name: Option<&str>) {
    let note = serde_json::json!({"system": system, "path": path, "name": name, "at": crate::recents::now_secs()});
    if let Err(e) = crate::fsutil::write_atomic(&data.join("android-playing.json"), note.to_string().as_bytes()) {
        eprintln!("could not save the running game for recovery: {e}");
    }
}

/// The ground: pure black, as the game's own first frames are.
pub const GROUND: u32 = crate::palette::VOID;
/// The title and the quiet line under it, fixed light tones with well over 4.5:1 on the black ground.
const TITLE: u32 = crate::palette::CHALK;
const QUIET: u32 = crate::palette::DUST;
/// The hairline around the cover, so a dark cover keeps its edge on the black.
const RIM: u32 = 0x3a3936;
/// The longest side a cover is decoded at for the start view.
pub const COVER_MAX: i32 = 1200;

/// The game's own box art for the start view, as the shelf that started it shows it (`covers::active_cover_path`): the
/// first of `places` (a data folder and the game's path there) that has one, decoded once and at most `max` pixels on a
/// side. None when no place has a cover the picture loader reads.
pub fn cover(places: &[(PathBuf, PathBuf)], system: &str, max: i32) -> Option<Image> {
    places
        .iter()
        .map(|(data, rom)| crate::covers::active_cover_path(data, system, rom))
        .filter(|path| path.is_file())
        .find_map(|path| crate::image::load_image_bounded(&path, max, max))
        .filter(|cover| cover.w > 0 && cover.h > 0)
}

/// The start view of `title` with `cover` on a screen of `panel` pixels, painted natively (`scaled_layout::Paint::Native`):
/// the screen's pixels, row by row.
pub fn render(text: &mut Text, panel: (u32, u32), cover: Option<&Image>, title: &str) -> Vec<u32> {
    use crate::scaled_layout;
    let n = scaled_layout::native_divisor_for(scaled_layout::Paint::Native, panel).unwrap_or(1);
    scaled_layout::set_step((panel.0 * n, panel.1 * n), panel);
    render_at(text, panel, n, cover, title)
}

/// [`render`] at `n` design pixels per screen pixel, for a frame whose step is set already (`scaled_layout::set_step`).
fn render_at(text: &mut Text, panel: (u32, u32), n: u32, cover: Option<&Image>, title: &str) -> Vec<u32> {
    let mut pixels = vec![GROUND; panel.0 as usize * panel.1 as usize];
    let mut c = Canvas::screen(&mut pixels, panel, n);
    paint(&mut c, text, cover, title);
    pixels
}

/// Lays out the start view on `c` (design pixels): the cover at about 56 % of the height (70 % of the width at most),
/// the title in up to two lines and the quiet "Starting…" under it, the whole block centred. Without a cover the title
/// is larger, in up to three lines. Paints over what `c` holds: the caller clears it to [`GROUND`].
pub fn paint(c: &mut Canvas, text: &mut Text, cover: Option<&Image>, title: &str) {
    use crate::{text::Face, type_scale};
    let (w, h) = (c.w, c.h);
    let short = w.min(h);
    let size = |share: f32, least: u32, most: u32| ((short as f32 * share).round() as u32).clamp(least, most);
    let (title_px, lines) = if cover.is_some() { (size(0.042, 18, 72), 2) } else { (size(0.06, 22, 96), 3) };
    let quiet_px = size(0.028, 14, 44);
    let text_w = w * 4 / 5;
    let name = title.trim();
    let names: Vec<String> = if name.is_empty() {
        Vec::new()
    } else {
        text.literal(|t| t.wrap_at_most(Face::Title, title_px, name, text_w, lines))
            .into_iter()
            .map(|line| text.fit_name(Face::Title, title_px, &line, text_w))
            .filter(|line| !line.trim().is_empty())
            .collect()
    };
    let quiet = format!("{}\u{2026}", &*text.translated("Starting"));
    let quiet = text.fit_name(Face::Body, quiet_px, &quiet, text_w);
    let (tp, qp) = (type_scale::px(title_px) as i32, type_scale::px(quiet_px) as i32);
    let step = tp * 6 / 5;
    let names_h = names.len() as i32 * step;
    // Text below the cover: the space above the title, the title, the space above the quiet line and the line itself.
    let under = if names.is_empty() { tp } else { tp + names_h + qp / 2 } + qp * 6 / 5;
    let fitted = cover
        .map(|img| {
            let room = ((h as f32 * 0.56) as i32).min(h * 23 / 25 - under).max(1);
            img.fit(w * 7 / 10, room)
        })
        .filter(|&(cw, ch)| cw > 0 && ch > 0);
    let block = fitted.map_or(0, |(_, ch)| ch) + if fitted.is_some() { under } else { names_h + qp / 2 + qp * 6 / 5 };
    // A touch above the middle, where the eye puts the centre of a screen.
    let top = ((h - block) / 2 - h / 40).max(0);
    let mut y = top;
    if let (Some(img), Some((cw, ch))) = (cover, fitted) {
        // On whole screen pixels (a 720x720 panel paints its 1440x1440 design at 2:1), and scaled to the screen's own
        // pixels: every cover pixel lands on exactly one screen pixel, no edge is mixed with the rim.
        let n = c.n();
        let snap = |v: i32| v.div_euclid(n) * n;
        let (cw, ch) = (snap(cw).max(n), snap(ch).max(n));
        let (x, y0) = (snap((w - cw) / 2), snap(y));
        glow(c, (x, y0, cw, ch), average(img), short / 16);
        let t = snap((short / 540).max(n)).max(n);
        c.frame(x - t, y0 - t, cw + 2 * t, ch + 2 * t, t, RIM);
        c.blit_scaled(&smooth(img, cw / n, ch / n), x, y0, cw, ch);
        y = y0 + ch + tp;
    }
    for line in &names {
        let lw = text.width(Face::Title, title_px, line);
        text.draw_name(c, Face::Title, title_px, (w - lw) / 2, y + tp * 4 / 5, TITLE, line);
        y += step;
    }
    if !names.is_empty() {
        y += qp / 2;
    }
    let qw = text.width(Face::Body, quiet_px, &quiet);
    text.draw_name(c, Face::Body, quiet_px, (w - qw) / 2, y + qp * 4 / 5, QUIET, &quiet);
}

/// The cover's mean colour, for the light around it.
fn average(img: &Image) -> u32 {
    let step = (img.px.len() / 4096).max(1);
    let (mut r, mut g, mut b, mut k) = (0u64, 0u64, 0u64, 0u64);
    for p in img.px.iter().step_by(step) {
        r += u64::from((p >> 16) & 0xff);
        g += u64::from((p >> 8) & 0xff);
        b += u64::from(p & 0xff);
        k += 1;
    }
    let k = k.max(1);
    ((r / k) << 16 | (g / k) << 8 | (b / k)) as u32
}

/// A faint light of the cover's own colour around (x, y, w, h), fading out over `reach`: the cover sits on the black
/// as on a lit shelf, never a hard cut-out.
fn glow(c: &mut Canvas, (x, y, w, h): (i32, i32, i32, i32), colour: u32, reach: i32) {
    let colour = crate::gfx::mix(colour, 0xffffff, 64);
    let reach = reach.max(1);
    let (x0, x1, y0, y1) = ((x - reach).max(0), (x + w + reach).min(c.w), (y - reach).max(0), (y + h + reach).min(c.h));
    for py in y0..y1 {
        let dy = (y - py).max(py - (y + h - 1)).max(0);
        for px in x0..x1 {
            let dx = (x - px).max(px - (x + w - 1)).max(0);
            if dx == 0 && dy == 0 {
                continue;
            }
            let d = ((dx * dx + dy * dy) as f32).sqrt() / reach as f32;
            if d >= 1.0 {
                continue;
            }
            let a = (1.0 - d) * (1.0 - d) * 34.0;
            if a >= 1.0 {
                c.blend(px, py, colour, a as u8);
            }
        }
    }
}

/// `img` at exactly `w` x `h`: box-filtered when it shrinks (`Image::resized`), bilinear when it grows, so a small cover
/// on a large panel stays smooth instead of blocky.
fn smooth(img: &Image, w: i32, h: i32) -> Image {
    let (w, h) = (w.max(1) as u32, h.max(1) as u32);
    if (img.w, img.h) == (w, h) {
        return Image { w, h, px: img.px.clone() };
    }
    if w <= img.w && h <= img.h {
        return img.resized(w as i32, h as i32);
    }
    let at = |dst: u32, len: u32, src: u32| -> (usize, usize, u32) {
        let f = ((dst as f32 + 0.5) * src as f32 / len as f32 - 0.5).clamp(0.0, (src - 1) as f32);
        let i = f.floor() as u32;
        (i as usize, (i + 1).min(src - 1) as usize, ((f - i as f32) * 256.0) as u32)
    };
    let cols: Vec<_> = (0..w).map(|x| at(x, w, img.w)).collect();
    let iw = img.w as usize;
    let mut px = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let (y0, y1, fy) = at(y, h, img.h);
        let (r0, r1) = (&img.px[y0 * iw..][..iw], &img.px[y1 * iw..][..iw]);
        for &(x0, x1, fx) in &cols {
            let top = crate::gfx::mix(r0[x0], r0[x1], fx);
            let bottom = crate::gfx::mix(r1[x0], r1[x1], fx);
            px.push(crate::gfx::mix(top, bottom, fy) & 0xffffff);
        }
    }
    Image { w, h, px }
}

/// The Handheld view's side of the hand-over to the player: from the middle of the launch fade it fades into the
/// player's start view of the same game, so the player's window opens onto the picture already shown. The cover is
/// read off the paint thread; until it is there (a few frames) nothing is added over the veil.
#[derive(Default)]
pub struct Bridge {
    rom: PathBuf,
    cover: Option<std::sync::Arc<std::sync::OnceLock<Option<Image>>>>,
    view: Option<((u32, u32), Vec<u32>)>,
}

impl Bridge {
    /// Starts reading the cover of `rom` (`system`) from `data_dir` for the next start view, once per game.
    pub fn prepare(&mut self, data_dir: &Path, system: &str, rom: &Path) {
        if self.cover.is_some() && self.rom == rom {
            return;
        }
        let cell = std::sync::Arc::new(std::sync::OnceLock::new());
        let (into, places, system) = (cell.clone(), vec![(data_dir.to_path_buf(), rom.to_path_buf())], system.to_string());
        std::thread::spawn(move || {
            let _ = into.set(cover(&places, &system, COVER_MAX));
        });
        *self = Bridge { rom: rom.to_path_buf(), cover: Some(cell), view: None };
    }

    /// Whether the start view of the prepared game can be painted (its cover read, or known to be missing).
    pub fn ready(&self) -> bool {
        self.cover.as_ref().is_some_and(|c| c.get().is_some())
    }

    /// Fades the start view of `title` over `c` by `shade` (0 = not yet, 256 = the start view alone), made once per
    /// screen size. Nothing before the cover is read.
    pub fn paint(&mut self, c: &mut Canvas, text: &mut Text, title: &str, shade: u32) {
        let Some(cover) = self.cover.as_ref().and_then(|c| c.get()) else { return };
        let n = c.n().max(1);
        let panel = ((c.w / n) as u32, (c.h / n) as u32);
        if self.view.as_ref().is_none_or(|(size, _)| *size != panel) {
            // At the frame's own step: the rest of the frame is painted at it too.
            let pixels = render_at(text, panel, n as u32, cover.as_ref(), title);
            self.view = Some((panel, pixels));
        }
        let Some((_, view)) = self.view.as_ref() else { return };
        fade_over(c, view, shade);
    }

    /// Forgets the game: the next launch reads its own cover.
    pub fn clear(&mut self) {
        *self = Bridge::default();
    }
}

/// Mixes `view` (the screen's pixels) over the canvas's screen pixels by `shade`/256; a canvas that does not hold the
/// whole screen takes the view only once it is whole (`shade` 256).
pub fn fade_over(c: &mut Canvas, view: &[u32], shade: u32) {
    if shade == 0 {
        return;
    }
    let dst = c.pixels_mut();
    if dst.len() != view.len() {
        return;
    }
    if shade >= 256 {
        dst.copy_from_slice(view);
        return;
    }
    let t = shade.min(255);
    for (d, &s) in dst.iter_mut().zip(view) {
        *d = crate::gfx::mix(*d, s, t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain placeholder case's brown (`media::case_look` 0x805038 and its shading).
    fn brownish(p: u32) -> bool {
        let (r, g, b) = ((p >> 16 & 0xff) as i32, (p >> 8 & 0xff) as i32, (p & 0xff) as i32);
        (r - 0x80).abs() < 48 && (g - 0x50).abs() < 48 && (b - 0x38).abs() < 48 && r - g >= 20 && r - b >= 40
    }

    fn quarters(cw: u32, ch: u32) -> Image {
        let quarter = |x: u32, y: u32| match (x * 2 / cw, y * 2 / ch) {
            (0, 0) => 0xd02020,
            (1, 0) => 0x2040d0,
            (0, _) => 0x20b040,
            _ => 0xe0c020,
        };
        Image { w: cw, h: ch, px: (0..cw * ch).map(|i| quarter(i % cw, i / cw)).collect() }
    }

    /// The Handheld view's bridge into the player: over the veiled shelf it fades into the player's start view of the
    /// same game, the game's own cover large and centred on black (the same pixels the player opens with), never the
    /// plain brown case; without a cover the title alone on black.
    #[test]
    fn the_launch_bridge_fades_into_the_players_start_view_never_a_brown_case() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let rom = Path::new("/storage/emulated/0/ROMs/snes/Super Castlevania IV (USA).sfc");
        let art = quarters(300, 220);
        let path = crate::covers::cover_path(data, "snes", rom);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, art.w, art.h);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let rgb: Vec<u8> = art.px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            encoder.write_header().unwrap().write_image_data(&rgb).unwrap();
        }
        std::fs::write(&path, bytes).unwrap();
        let mut text = Text::builtin();
        let lit = |p: u32| matches!(p & 0xffffff, 0xd02020 | 0x2040d0 | 0x20b040 | 0xe0c020);
        for panel in [(1920u32, 1080u32), (1280, 960), (720, 720), (640, 480)] {
            let (w, h) = (panel.0 as usize, panel.1 as usize);
            let n = crate::scaled_layout::native_divisor_for(crate::scaled_layout::Paint::Native, panel).unwrap_or(1);
            let shelf = 0x302418u32;
            for (system, game, with_cover) in [("snes", rom, true), ("snes", Path::new("/roms/snes/No Art.sfc"), false)] {
                let mut bridge = Bridge::default();
                bridge.prepare(data, system, game);
                let t0 = std::time::Instant::now();
                while !bridge.ready() {
                    assert!(t0.elapsed().as_secs() < 10, "the cover is read");
                    std::thread::yield_now();
                }
                let player = render(&mut text, panel, with_cover.then_some(&art), "Super Castlevania IV");
                let mut px = vec![shelf; w * h];
                let mut c = Canvas::screen(&mut px, panel, n);
                bridge.paint(&mut c, &mut text, "Super Castlevania IV", 256);
                let shown = px.iter().filter(|&&p| lit(p)).count();
                let at = |x: usize, y: usize| px[y * w + x] & 0xffffff;
                let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| lit(at(x, y)))).collect();
                let cols: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| lit(at(x, y)))).collect();
                // Where the cover is (none without one): the brown of a plain case anywhere else is the old placeholder.
                let (l, r, t, b) = match (cols.first(), cols.last(), rows.first(), rows.last()) {
                    (Some(&l), Some(&r), Some(&t), Some(&b)) => (l, r, t, b),
                    _ => (w, 0, h, 0),
                };
                let outside = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).filter(|&(x, y)| x < l || x > r || y < t || y > b);
                let brown = outside.into_iter().filter(|&(x, y)| brownish(px[y * w + x])).count();
                assert_eq!(brown, 0, "{panel:?} cover={with_cover}: no plain brown case ({brown} brown pixels)");
                if with_cover {
                    assert!(shown * 100 >= w * h * 12, "{panel:?}: the cover large ({shown} of {} pixels)", w * h);
                    assert!(((l + r) as i64 - (w as i64 - 1)).abs() <= 2, "{panel:?}: centred across ({l}..{r})");
                    assert_eq!(at(l + (r - l) / 4, t + 4), 0xd02020, "{panel:?}: the cover's own top left");
                } else {
                    assert_eq!(shown, 0, "{panel:?}: nothing made up without a cover");
                    assert!(px.iter().filter(|&&p| p & 0xffffff != 0).count() > 200, "{panel:?}: the title is to be seen");
                }
                assert_eq!((px[0] & 0xffffff, px[w * h - 1] & 0xffffff), (0, 0), "{panel:?}: black ground");
                assert!(px == player, "{panel:?} cover={with_cover}: the same picture the player opens with");
                // Halfway: the veiled shelf and the start view mixed, no third picture.
                let mut half = vec![shelf; w * h];
                bridge.paint(&mut Canvas::screen(&mut half, panel, n), &mut text, "Super Castlevania IV", 128);
                let i = h / 2 * w + w / 2;
                assert_eq!(half[i] & 0xffffff, crate::gfx::mix(shelf, player[i], 128) & 0xffffff, "{panel:?}: a plain mix");
            }
        }
    }
}
