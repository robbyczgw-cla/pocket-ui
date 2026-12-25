//! The game's own label from ScreenScraper ([docs/SCREENSCRAPER.md](../docs/SCREENSCRAPER.md), `Face::SupportTexture`
//! and `Face::Support`) on the cartridge, card or disc pocket-ui draws (`media::game_pic_labelled`,
//! `media::disc_pic_labelled`): so in the game box, beside the Cabinet's case and on its way into the console
//! (`insert_rig`, which maps the whole picture onto the slot in perspective). A game without one keeps the cover's art on
//! its label, as before.
//!
//! A label is cut out of its picture (the label alone, the label's place on a picture of the whole cartridge, or a
//! disc's round face) and kept in its own full colours, `media::LABEL_DETAIL` times finer than the template, so it is
//! scaled down to the screen sharp and never stretched (owner 26.11.2026: a muted, posterised label looked paler than the
//! cover's art it replaced). Made on a thread of its own ([`Labels`]), never in a frame; the frame asks, gets `None`
//! until it is there, and the cover stands in meanwhile.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crate::image::Image;
use crate::media::{DiscKind, Game};
use crate::screenscraper::Face;

/// A picture with its alpha, 0xAARRGGBB (`image::Image` drops the alpha onto black: a disc's or a cartridge's
/// picture is cut out by it here).
pub struct Rgba {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u32>,
}

/// A PNG with its alpha, or a JPEG (all opaque) whatever the file is called: a picture put there by hand may be one. None
/// for a broken file or one larger than `image::size_ok` allows.
pub fn load_rgba(path: &Path) -> Option<Rgba> {
    let mut file = std::io::BufReader::new(crate::background_io::open(path).ok()?);
    if crate::image::is_jpeg(std::io::BufRead::fill_buf(&mut file).ok()?) {
        let img = crate::image::read_jpeg(file)?;
        return Some(Rgba { w: img.w, h: img.h, px: img.px.into_iter().map(|p| 0xff00_0000 | p).collect() });
    }
    let mut reader = crate::image::png_reader(file)?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let argb = |r: u8, g: u8, b: u8, a: u8| (a as u32) << 24 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
    let px: Vec<u32> = match info.color_type {
        png::ColorType::Rgb => data.chunks_exact(3).map(|p| argb(p[0], p[1], p[2], 255)).collect(),
        png::ColorType::Rgba => data.chunks_exact(4).map(|p| argb(p[0], p[1], p[2], p[3])).collect(),
        png::ColorType::Grayscale => data.iter().map(|g| argb(*g, *g, *g, 255)).collect(),
        png::ColorType::GrayscaleAlpha => data.chunks_exact(2).map(|p| argb(p[0], p[0], p[0], p[1])).collect(),
        // Never comes out of `png_reader`: it expands a palette (with its transparency) to RGB or RGBA.
        png::ColorType::Indexed => return None,
    };
    (px.len() == (info.width * info.height) as usize).then_some(Rgba { w: info.width, h: info.height, px })
}

/// What a label goes on: a cartridge's or card's label (its template's size and label, template pixels), a 3DS game
/// card (whose `support-2D` photo may carry a side tab on the right), a PSP UMD's circular print inside its caddy, or
/// a round disc's print (its diameter in template pixels).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Cart { size: (i32, i32), label: (i32, i32, i32, i32) },
    Card3ds { size: (i32, i32), label: (i32, i32, i32, i32) },
    Umd { size: (i32, i32), label: (i32, i32, i32, i32) },
    Disc { diameter: i32 },
}

impl Target {
    /// The label of `system`'s medium for the game file `rom`: None for one that takes no real label (a memory card,
    /// or a system pocket-ui draws no medium for).
    pub fn of(system: &str, rom: &str) -> Option<Target> {
        Self::of_game(Game::of(system, rom), system)
    }

    /// The label target for an already-chosen rendered medium `g` of `system` (ensures `launch_game_pic` and
    /// `deck_game` match the template even when `insert_scene::scene_system` maps an alias system).
    pub fn of_game(g: Game, system: &str) -> Option<Target> {
        if g.is_round() {
            let kind = DiscKind::of(system);
            if kind == DiscKind::Umd {
                let (size, label) = crate::media::umd_label_cell();
                return Some(Target::Umd { size, label });
            }
            return crate::media::disc_diameter(kind).map(|diameter| Target::Disc { diameter });
        }
        if g == Game::Memory {
            return None;
        }
        let (size, label) = crate::media::label_cell(g)?;
        Some(if g == Game::Card3ds {
            Target::Card3ds { size, label }
        } else {
            Target::Cart { size, label }
        })
    }

    /// The pictures that can give it, best first: a cartridge's flat label scan, else the picture of the whole cartridge
    /// (its label cut out where the template has it); a disc's or UMD's picture (cut out), else its flat scan.
    pub fn faces(self) -> [Face; 2] {
        match self {
            Target::Cart { .. } | Target::Card3ds { .. } => [Face::SupportTexture, Face::Support],
            Target::Disc { .. } | Target::Umd { .. } => [Face::Support, Face::SupportTexture],
        }
    }
}

/// The part of `img` that is the thing itself: its opaque pixels. ScreenScraper's pictures come cut out (a cartridge's,
/// a disc's photo on transparency) or cropped to the label already (a label scan, its own black, white or grey edge part
/// of the label, never trimmed). (x, y, w, h); None for a picture with nothing in it.
pub fn content_box(img: &Rgba) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = (img.w, img.h);
    if w == 0 || h == 0 {
        return None;
    }
    let solid = |x: u32, y: u32| img.px[(y * w + x) as usize] >> 24 >= 128;
    // A row or column counts when a few of its pixels do (a stray pixel of a cut-out's soft edge does not).
    let need_row = (w / 50).max(1);
    let need_col = (h / 50).max(1);
    let rows: Vec<bool> = (0..h).map(|y| (0..w).filter(|&x| solid(x, y)).count() as u32 >= need_row).collect();
    let cols: Vec<bool> = (0..w).map(|x| (0..h).filter(|&y| solid(x, y)).count() as u32 >= need_col).collect();
    let (y0, y1) = (rows.iter().position(|r| *r)?, rows.iter().rposition(|r| *r)?);
    let (x0, x1) = (cols.iter().position(|c| *c)?, cols.iter().rposition(|c| *c)?);
    let b = (x0 as u32, y0 as u32, (x1 - x0 + 1) as u32, (y1 - y0 + 1) as u32);
    // Nothing worth a label: a few pixels of a broken picture.
    (b.2 >= 8 && b.3 >= 8).then_some(b)
}

/// The region `(x, y, w, h)` of `img` (source pixels, it may reach past the picture: transparent there) as an opaque 0RGB
/// picture `ow` x `oh`, each pixel the mean of its part of the region, a cut-out's edge laid on `under`. Never larger than
/// asked: a huge or oddly shaped file costs no more memory than its result (an 8192 x 512 disc picture
/// squared at full size took half a gigabyte). Each pixel reads at most `SAMPLES` x `SAMPLES` points of its part.
fn sample(img: &Rgba, (x, y, w, h): (f64, f64, f64, f64), ow: u32, oh: u32, under: u32) -> Image {
    const SAMPLES: u32 = 6;
    let (ow, oh) = (ow.max(1), oh.max(1));
    let (fx, fy) = (w / ow as f64, h / oh as f64);
    let (nx, ny) = ((fx.ceil() as u32).clamp(1, SAMPLES), (fy.ceil() as u32).clamp(1, SAMPLES));
    let mut px = Vec::with_capacity((ow * oh) as usize);
    for oy in 0..oh {
        for ox in 0..ow {
            let (mut acc, mut n) = ([0u32; 3], 0u32);
            for j in 0..ny {
                let sy = (y + (oy as f64 + (j as f64 + 0.5) / ny as f64) * fy).floor();
                for i in 0..nx {
                    let sx = (x + (ox as f64 + (i as f64 + 0.5) / nx as f64) * fx).floor();
                    let p = if sx >= 0.0 && sy >= 0.0 && (sx as u32) < img.w && (sy as u32) < img.h { img.px[(sy as u32 * img.w + sx as u32) as usize] } else { 0 };
                    let c = crate::gfx::mix(under, p & 0xffffff, p >> 24);
                    for (a, s) in acc.iter_mut().zip([16, 8, 0]) {
                        *a += c >> s & 0xff;
                    }
                    n += 1;
                }
            }
            px.push((acc[0] / n) << 16 | (acc[1] / n) << 8 | acc[2] / n);
        }
    }
    Image { w: ow, h: oh, px }
}

/// The longest side a label is cut at before it is fitted to its place: four times the largest template label, so its
/// fitting still averages, and a few hundred kilobytes at most.
const WORK_EDGE: u32 = 600;

/// Keep the entire scan, including lettering near its edges. Fill any spare paper in its own colour.
fn fit_label(img: &Image, (w, h): (i32, i32), edge: u32) -> Image {
    let (fw, fh) = img.fit(w, h);
    let inner = img.resized(fw.max(1), fh.max(1));
    let mut out = Image { w: w as u32, h: h as u32, px: vec![edge; (w * h) as usize] };
    let (ox, oy) = ((w - inner.w as i32) / 2, (h - inner.h as i32) / 2);
    for y in 0..inner.h as i32 {
        let at = ((oy + y) * w + ox) as usize;
        out.px[at..at + inner.w as usize].copy_from_slice(&inner.px[(y as u32 * inner.w) as usize..((y as u32 + 1) * inner.w) as usize]);
    }
    out
}

/// The colour of a label's own edge: the mean of the opaque pixels along the rim of `bx` (what fills a label's place
/// round a label of another shape, and its cut-off corners).
fn edge_colour(img: &Rgba, (x, y, w, h): (u32, u32, u32, u32)) -> u32 {
    // A little way in: a scan's very edge is often a lighter cut line (the Genesis label's).
    let (ix, iy) = ((w / 30).max(1).min((w - 1) / 2), (h / 30).max(1).min((h - 1) / 2));
    let (l, r, t, b) = (x + ix, x + w - 1 - ix, y + iy, y + h - 1 - iy);
    let ring = (l..=r).flat_map(|xx| [(xx, t), (xx, b)]).chain((t..=b).flat_map(|yy| [(l, yy), (r, yy)]));
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    let mut solid = true;
    for (xx, yy) in ring {
        let p = img.px[(yy * img.w + xx) as usize];
        solid &= p == img.px[(t * img.w + l) as usize];
        if p >> 24 >= 200 {
            for (i, s) in [16, 8, 0].into_iter().enumerate() {
                sum[i] += (p >> s & 0xff) as u64;
            }
            n += 1;
        }
    }
    // If the inset already crosses the artwork, extend a solid outer border
    // instead of averaging the colours of the lettering into the margin.
    if !solid {
        let rim = img.px[(y * img.w + x) as usize];
        let same = |xx, yy| img.px[(yy * img.w + xx) as usize] == rim;
        if rim >> 24 >= 200
            && (x..x + w).all(|xx| same(xx, y) && same(xx, y + h - 1))
            && (y..y + h).all(|yy| same(x, yy) && same(x + w - 1, yy))
        {
            return rim & 0xffffff;
        }
    }
    if n == 0 {
        return 0x808080;
    }
    ((sum[0] / n) << 16 | (sum[1] / n) << 8 | sum[2] / n) as u32
}

/// Whether at least half of a grid of sample points in `(x, y, w, h)` of `img` have solid pixels (`alpha >= 128`).
/// Guards against a broken or weirdly cropped `support-2D` whose label region falls on transparent space.
fn region_has_pixels(img: &Rgba, (x, y, w, h): (f64, f64, f64, f64)) -> bool {
    const N: u32 = 8;
    let (mut solid, mut total) = (0u32, 0u32);
    for j in 0..N {
        let sy = (y + (j as f64 + 0.5) * h / N as f64).floor() as i64;
        for i in 0..N {
            let sx = (x + (i as f64 + 0.5) * w / N as f64).floor() as i64;
            total += 1;
            if sx >= 0 && sy >= 0 && (sx as u32) < img.w && (sy as u32) < img.h && (img.px[(sy as u32 * img.w + sx as u32) as usize] >> 24) >= 128 {
                solid += 1;
            }
        }
    }
    solid * 2 >= total
}

/// Clamps a float region `(x, y, w, h)` into `img`'s integer bounds for `edge_colour`.
fn clamp_box(img: &Rgba, (x, y, w, h): (f64, f64, f64, f64)) -> (u32, u32, u32, u32) {
    let x0 = (x.floor().max(0.0) as u32).min(img.w.saturating_sub(1));
    let y0 = (y.floor().max(0.0) as u32).min(img.h.saturating_sub(1));
    let x1 = ((x + w).ceil().max(1.0) as u32).clamp(x0 + 1, img.w);
    let y1 = ((y + h).ceil().max(1.0) as u32).clamp(y0 + 1, img.h);
    (x0, y0, x1 - x0, y1 - y0)
}

/// A label ready to print, from the picture `img` of the face `face`, in its own colours: for a cartridge or card the
/// label alone at `LABEL_DETAIL` times the template's label size, for a disc its round face as a square of
/// `LABEL_DETAIL` times the template's diameter. None when the picture has nothing in it.
pub fn prepare(img: &Rgba, face: Face, target: Target) -> Option<Image> {
    let bx = content_box(img)?;
    let made = match target {
        Target::Cart { size: (cw, ch), label: (lx, ly, lw, lh) }
        | Target::Card3ds { size: (cw, ch), label: (lx, ly, lw, lh) }
        | Target::Umd { size: (cw, ch), label: (lx, ly, lw, lh) } => {
            let (lw, lh) = (lw.max(1), lh.max(1));
            // Made `LABEL_DETAIL` times finer than the template, so it is scaled down to the screen, sharp.
            let out = (lw * crate::media::LABEL_DETAIL, lh * crate::media::LABEL_DETAIL);
            // A picture of the whole cartridge, card or UMD (ScreenScraper's support-2D): its label where the template
            // has it. A flat label scan (support-texture) is the label already.
            let (bx0, by0, mut bw, bh) = (bx.0 as f64, bx.1 as f64, bx.2 as f64, bx.3 as f64);
            // A real 3DS cartridge photo carries a protruding tab on its right side (~38x33 mm vs the 35x33 mm body):
            // trim that extra right width so the label crops cleanly over the sticker, not over the tab.
            if matches!(target, Target::Card3ds { .. }) && face == Face::Support && bw / bh.max(1.0) > 1.10 {
                bw = (bh * (35.0 / 33.0)).min(bw);
            }
            let region = if face == Face::Support {
                let (fx, fy) = (bw / cw.max(1) as f64, bh / ch.max(1) as f64);
                (bx0 + lx as f64 * fx, by0 + ly as f64 * fy, (lw as f64 * fx).max(1.0), (lh as f64 * fy).max(1.0))
            } else {
                (bx0, by0, bw, bh)
            };
            if !region_has_pixels(img, region) {
                return None;
            }
            let edge = edge_colour(img, clamp_box(img, region));
            let k = (WORK_EDGE as f64 / region.2.max(region.3)).min(1.0);
            let whole = sample(img, region, (region.2 * k).round().max(1.0) as u32, (region.3 * k).round().max(1.0) as u32, edge);
            fit_label(&whole, out, edge)
        }
        Target::Disc { diameter } => {
            // The disc's square round its middle: a disc photographed whole is round in its box; a scan cut off at a
            // side still keeps its middle there. Sampled straight at the template's diameter.
            let side = bx.2.max(bx.3) as f64;
            let (cx, cy) = (bx.0 as f64 + bx.2 as f64 / 2.0, bx.1 as f64 + bx.3 as f64 / 2.0);
            let d = (diameter.max(1) * crate::media::LABEL_DETAIL) as u32;
            sample(img, (cx - side / 2.0, cy - side / 2.0, side, side), d, d, 0x101010)
        }
    };
    Some(made)
}

/// The label file of a game, the best of `target`'s faces that is on the card.
pub fn file(data_dir: &Path, system: &str, rom: &Path, target: Target) -> Option<(PathBuf, Face)> {
    target.faces().into_iter().find_map(|face| crate::screenscraper::existing(data_dir, face, system, rom).map(|p| (p, face)))
}

/// Makes the first usable label of `target`'s faces on the card in `Target::faces` order, so a corrupt or rejected
/// first file falls back to the second source.
pub fn make_best(data_dir: &Path, system: &str, rom: &Path, target: Target) -> Option<Image> {
    target.faces().into_iter().find_map(|face| {
        let p = crate::screenscraper::existing(data_dir, face, system, rom)?;
        make(&p, face, target)
    })
}

/// A game without a label file is looked for again after this long (a ScreenScraper run may have brought it).
pub const MISSING_AGAIN: Duration = Duration::from_secs(30);

enum State {
    Missing(Instant),
    Loading,
    /// The label, and when it was last asked for (the least recent goes first when there are [`KEEP`]).
    Ready(Arc<Image>, Instant),
}

/// The most labels kept made (every label rested on stayed): about 20 MB at most, a long walk
/// along a shelf makes the oldest again when it comes back.
pub const KEEP: usize = 48;

/// The most `Missing` entries kept in the cache so walking a very large library stays bounded in memory.
pub const KEEP_MISSING: usize = 256;

/// The most label jobs queued or loading at once (bounded worker channel and `State::Loading` entries).
pub const MAX_PENDING: usize = 64;

type Made = Arc<Mutex<HashMap<(String, PathBuf, Target), State>>>;

/// Called on the labels' thread when a label is made, so a frame shows it without waiting for a button.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// Puts `state` in, keeping `Ready` bounded to [`KEEP`] and `Missing` bounded to [`KEEP_MISSING`] by evicting the
/// oldest entry of that kind.
fn keep(made: &mut HashMap<(String, PathBuf, Target), State>, key: (String, PathBuf, Target), state: State) {
    made.insert(key, state);
    let ready = made.values().filter(|s| matches!(s, State::Ready(..))).count();
    if ready > KEEP {
        let oldest = made.iter().filter_map(|(k, s)| match s { State::Ready(_, at) => Some((k.clone(), *at)), _ => None }).min_by_key(|(_, at)| *at);
        if let Some((k, _)) = oldest {
            made.remove(&k);
        }
    }
    let missing = made.values().filter(|s| matches!(s, State::Missing(..))).count();
    if missing > KEEP_MISSING {
        let oldest = made.iter().filter_map(|(k, s)| match s { State::Missing(at) => Some((k.clone(), *at)), _ => None }).min_by_key(|(_, at)| *at);
        if let Some((k, _)) = oldest {
            made.remove(&k);
        }
    }
}

/// A label to make: for which target, of which game (system, ROM).
type Job = (Target, String, PathBuf);

/// The labels made so far, by game and target, and the thread that makes them (started on the first label asked for).
pub struct Labels {
    data_dir: PathBuf,
    made: Made,
    tx: Option<mpsc::SyncSender<Job>>,
    wake: Option<Wake>,
    /// Made at once in the asking thread (snapshots and tests: a picture is all there in its first frame).
    pub sync: bool,
}

impl Labels {
    /// `wake` runs on the labels' thread after each label is made (the App asks for a frame).
    pub fn new(data_dir: &Path, wake: Option<Wake>) -> Labels {
        Labels { data_dir: data_dir.to_path_buf(), made: Arc::default(), tx: None, wake, sync: false }
    }

    /// The label of `system`'s game `rom` for `target`, when it is made; asks the thread for it the first time (and
    /// a game without one again after [`MISSING_AGAIN`]). Never reads or decodes in the caller's thread unless `sync`.
    pub fn get(&mut self, system: &str, rom: &Path, target: Target) -> Option<Arc<Image>> {
        let key = (system.to_string(), rom.to_path_buf(), target);
        {
            let mut made = self.made.lock().unwrap();
            match made.get_mut(&key) {
                Some(State::Ready(img, at)) => {
                    *at = Instant::now();
                    return Some(img.clone());
                }
                Some(State::Loading) => return None,
                Some(State::Missing(at)) if at.elapsed() < MISSING_AGAIN => return None,
                _ => {}
            }
            if !self.sync {
                let loading = made.values().filter(|s| matches!(s, State::Loading)).count();
                if loading >= MAX_PENDING {
                    return None;
                }
                made.insert(key.clone(), State::Loading);
            }
        }
        if self.sync {
            let img = make_best(&self.data_dir, system, rom, target).map(Arc::new);
            keep(&mut self.made.lock().unwrap(), key, img.clone().map_or(State::Missing(Instant::now()), |i| State::Ready(i, Instant::now())));
            return img;
        }
        let tx = self.tx.get_or_insert_with(|| start(self.data_dir.clone(), self.made.clone(), self.wake.clone()));
        if tx.try_send((target, key.0.clone(), key.1.clone())).is_err() {
            let mut made = self.made.lock().unwrap();
            if matches!(made.get(&key), Some(State::Loading)) {
                made.remove(&key);
            }
        }
        None
    }

    /// Every label made again when next asked for: a ScreenScraper run brought new pictures (a label scan where only the
    /// cartridge's photo was, a label where there was none), `App::covers_changed`.
    pub fn forget(&mut self) {
        self.made.lock().unwrap().clear();
    }
}

/// A label from its file: read, cut and printed (`prepare`).
pub fn make(path: &Path, face: Face, target: Target) -> Option<Image> {
    prepare(&load_rgba(path)?, face, target)
}

fn start(data_dir: PathBuf, made: Made, wake: Option<Wake>) -> mpsc::SyncSender<Job> {
    let (tx, rx) = mpsc::sync_channel::<Job>(MAX_PENDING);
    let _ = std::thread::Builder::new().name("real-labels".into()).spawn(move || {
        for (target, system, rom) in rx {
            // Paused while a game runs (`background_io`): the label is made when the shelf is back.
            let img = crate::background_io::job(|| make_best(&data_dir, &system, &rom, target));
            let made_one = matches!(img, Some(Some(_)));
            let state = match img {
                Some(Some(img)) => State::Ready(Arc::new(img), Instant::now()),
                Some(None) => State::Missing(Instant::now()),
                // Cancelled: asked again on the next frame that wants it.
                None => State::Missing(Instant::now() - MISSING_AGAIN),
            };
            keep(&mut made.lock().unwrap(), (system, rom, target), state);
            if made_one {
                if let Some(wake) = &wake {
                    wake();
                }
            }
        }
    });
    tx
}

#[cfg(test)]
#[path = "real_label_tests.rs"]
mod tests;
