//! Pocket TV CRT stage renderer and bounded asynchronous slideshow loader (`B-020`).
//!
//! Draws a crisp native CRT bezel, aspect-preserved game picture (live `pocket-core --showcase`
//! frame, smooth `Title -> Snap` slideshow crossfade, or console-sprite standby), subtle scanlines,
//! channel-switch static burst, and a gentle auto-fading corner overlay (`System badge + Title +
//! favourite star + compact button hints`) across all resolutions, text sizes, and Barlow/Retro styles.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use crate::cabinet_art::Pic;
use crate::gfx::{mix, Canvas};
use crate::image::Image;
use crate::text::{Face, Text};

use super::{
    zoom_rect, FavOsd, BADGE_LIVE, HINT_BACK, HINT_CHANNEL, HINT_FAV, HINT_FAVOURITE, HINT_NEXT,
    HINT_PLAY, OSD_UNPLAYED_FALLBACK,
};

/// Maximum decoded slideshow slots retained in RAM (keeps memory strictly bounded on 512 MB handhelds).
pub const SLIDESHOW_CACHE_CAP: usize = 4;
/// Maximum decoded pixel dimensions for a slideshow picture (caps each slot to <= ~2.7 MB).
pub const MAX_SLIDESHOW_W: u32 = 960;
pub const MAX_SLIDESHOW_H: u32 = 720;

/// One game's local slideshow request (read strictly from local disk, zero network I/O).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SlideshowWant {
    pub system: String,
    pub rom: PathBuf,
    pub cover: Option<PathBuf>,
}

/// Decoded local artwork for one Pocket TV channel slot.
#[derive(Clone, Debug)]
pub struct SlideshowMedia {
    /// First picture shown (`Title` when both Title and Snap exist, else `Snap`, else `lastframe`/`cover`).
    pub primary: Arc<Image>,
    /// Optional second picture (`Snap`) faded in smoothly at `SLIDESHOW_SWAP_AT` (8 s).
    pub secondary: Option<Arc<Image>>,
}

/// Resolves local artwork paths for one game without touching the network:
/// - Both `Title` and `Snap` -> `(Some(Title), Some(Snap))` (enables the 8 s attract crossfade)
/// - `Snap` alone -> `(Some(Snap), None)`
/// - `Title` alone -> `(Some(Title), None)`
/// - Fallback: player's own resume/lastframe screenshot -> `(Some(lastframe), None)`
/// - Fallback: local box cover -> `(Some(cover), None)`
pub fn resolve_slideshow_paths(
    data_dir: &Path,
    system: &str,
    rom: &Path,
    cover: Option<&Path>,
) -> (Option<PathBuf>, Option<PathBuf>) {
    let title = crate::game_pictures::path(data_dir, crate::game_pictures::Kind::Title, system, rom);
    let snap = crate::game_pictures::path(data_dir, crate::game_pictures::Kind::Snap, system, rom);
    let has_title = title.is_file();
    let has_snap = snap.is_file();
    if has_title && has_snap {
        return (Some(title), Some(snap));
    }
    if has_snap {
        return (Some(snap), None);
    }
    if has_title {
        return (Some(title), None);
    }
    if let Some(src) = crate::launch_picture::source(data_dir, system, rom) {
        let p = match src {
            crate::launch_picture::Source::Resume(p) | crate::launch_picture::Source::Kept(p) => p,
        };
        if p.is_file() {
            return (Some(p), None);
        }
    }
    if let Some(c) = cover.filter(|p| p.is_file()) {
        return (Some(c.to_path_buf()), None);
    }
    (None, None)
}

fn load_bounded_image(path: &Path) -> Option<Image> {
    let img = crate::image::load_image(path)?;
    if img.w == 0 || img.h == 0 {
        return None;
    }
    if img.w <= MAX_SLIDESHOW_W && img.h <= MAX_SLIDESHOW_H {
        return Some(img);
    }
    let sx = MAX_SLIDESHOW_W as f32 / img.w as f32;
    let sy = MAX_SLIDESHOW_H as f32 / img.h as f32;
    let s = sx.min(sy);
    let nw = ((img.w as f32 * s).round() as u32).clamp(1, MAX_SLIDESHOW_W);
    let nh = ((img.h as f32 * s).round() as u32).clamp(1, MAX_SLIDESHOW_H);
    Some(downscale_image(&img, nw, nh))
}

fn downscale_image(src: &Image, dst_w: u32, dst_h: u32) -> Image {
    let mut px = vec![0u32; (dst_w * dst_h) as usize];
    for y in 0..dst_h {
        let sy = ((y as u64 * src.h as u64) / dst_h as u64).min(src.h as u64 - 1) as usize;
        let srow = &src.px[sy * src.w as usize..(sy + 1) * src.w as usize];
        let drow = &mut px[(y * dst_w) as usize..((y + 1) * dst_w) as usize];
        for x in 0..dst_w {
            let sx = ((x as u64 * src.w as u64) / dst_w as u64).min(src.w as u64 - 1) as usize;
            drow[x as usize] = srow[sx];
        }
    }
    Image { w: dst_w, h: dst_h, px }
}

fn load_slideshow_media(data_dir: &Path, w: &SlideshowWant) -> Option<SlideshowMedia> {
    let (p1, p2) = resolve_slideshow_paths(data_dir, &w.system, &w.rom, w.cover.as_deref());
    let first = p1.as_deref().and_then(load_bounded_image)?;
    let second = p2.as_deref().and_then(load_bounded_image).map(Arc::new);
    Some(SlideshowMedia {
        primary: Arc::new(first),
        secondary: second,
    })
}

/// Non-blocking, bounded background loader for Pocket TV slideshow artwork.
pub struct SlideshowLoader {
    tx: Option<Sender<(u64, SlideshowWant)>>,
    rx: Option<Receiver<(u64, SlideshowWant, Option<Option<SlideshowMedia>>)>>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    generation: u64,
    data_dir: PathBuf,
    done: HashMap<SlideshowWant, Option<SlideshowMedia>>,
    order: VecDeque<SlideshowWant>,
    asked: HashSet<SlideshowWant>,
}

impl SlideshowLoader {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            tx: None,
            rx: None,
            wake: None,
            generation: 0,
            data_dir: data_dir.to_path_buf(),
            done: HashMap::new(),
            order: VecDeque::new(),
            asked: HashSet::new(),
        }
    }

    pub fn with_wake(data_dir: &Path, wake: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self {
            wake: Some(wake),
            ..Self::new(data_dir)
        }
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.done.clear();
        self.order.clear();
        self.asked.clear();
    }

    pub fn cached_len(&self) -> usize {
        self.done.len()
    }

    fn start(&mut self) {
        let (tx, jobs) = channel::<(u64, SlideshowWant)>();
        let (back, rx) = channel();
        let dir = self.data_dir.clone();
        let wake = self.wake.clone();
        let started = std::thread::Builder::new().name("pocket-tv-art".into()).spawn(move || {
            while let Ok((mut gen, mut want)) = jobs.recv() {
                while let Ok((newer_gen, newer)) = jobs.try_recv() {
                    let _ = back.send((gen, want, None));
                    gen = newer_gen;
                    want = newer;
                }
                let media = load_slideshow_media(&dir, &want);
                if back.send((gen, want, Some(media))).is_err() {
                    break;
                }
                if let Some(wake) = &wake {
                    wake();
                }
            }
        });
        if started.is_ok() {
            self.tx = Some(tx);
            self.rx = Some(rx);
        }
    }

    /// Drains finished background decodes. Returns `true` when at least one new entry arrived.
    pub fn poll(&mut self) -> bool {
        let mut arrived = Vec::new();
        {
            let Some(rx) = &self.rx else { return false };
            while let Ok((gen, want, res)) = rx.try_recv() {
                if gen != self.generation {
                    continue;
                }
                arrived.push((want, res));
            }
        }
        let mut any = false;
        for (want, res) in arrived {
            self.asked.remove(&want);
            let Some(media) = res else { continue };
            self.insert(want, media);
            any = true;
        }
        any
    }

    fn insert(&mut self, want: SlideshowWant, media: Option<SlideshowMedia>) {
        if !self.done.contains_key(&want) {
            self.order.push_back(want.clone());
        }
        self.done.insert(want, media);
        while self.order.len() > SLIDESHOW_CACHE_CAP {
            if let Some(old) = self.order.pop_front() {
                self.done.remove(&old);
            }
        }
    }

    /// Returns `Some(media)` when resolved (`Some(None)` if no artwork exists), or `None` while loading asynchronously.
    pub fn get(&mut self, want: &SlideshowWant) -> Option<Option<SlideshowMedia>> {
        if let Some(v) = self.done.get(want) {
            return Some(v.clone());
        }
        if !self.asked.contains(want) {
            if self.tx.is_none() {
                self.start();
            }
            if let Some(tx) = &self.tx {
                if tx.send((self.generation, want.clone())).is_ok() {
                    self.asked.insert(want.clone());
                }
            }
        }
        None
    }

    /// Synchronous decode for deterministic snapshots and tests.
    pub fn settle(&mut self, want: &SlideshowWant) -> Option<SlideshowMedia> {
        let media = load_slideshow_media(&self.data_dir, want);
        self.insert(want.clone(), media.clone());
        media
    }
}

/// Complete, pure render state for the Pocket TV CRT stage.
pub struct StageSnapshot<'a> {
    pub system: &'a str,
    pub system_label: &'a str,
    pub game_title: &'a str,
    pub is_favourite: bool,
    pub is_live: bool,
    pub channel_number: u64,
    pub anchor: (i32, i32, i32, i32),
    pub zoom: f32,
    pub osd_alpha: u32,
    pub osd_drift: (i32, i32),
    pub static_alpha: Option<f32>,
    pub static_seed: u64,
    pub swap_alpha: f32,
    pub fav_osd: Option<FavOsd>,
    pub unplayed_fallback: bool,
    pub live_pic: Option<&'a Pic>,
    pub primary_img: Option<&'a Image>,
    pub secondary_img: Option<&'a Image>,
    pub confirm_key: &'a str,
    pub cancel_key: &'a str,
}

/// Computes the inner CRT glass rectangle `(x, y, w, h)` for a given stage rectangle.
pub fn stage_glass_rect(stage: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (sx, sy, sw, sh) = stage;
    let short = sw.min(sh);
    let bezel = ((short as f32 * 0.032).round() as i32).clamp(6, 30);
    // Slightly thicker bottom chin for the warm power indicator LED, like a classic CRT TV.
    let chin = ((short as f32 * 0.044).round() as i32).clamp(8, 42);
    let gx = sx + bezel;
    let gy = sy + bezel;
    let gw = (sw - 2 * bezel).max(4);
    let gh = (sh - bezel - chin).max(4);
    (gx, gy, gw, gh)
}

/// Paints the full Pocket TV CRT stage (zoom transition, native CRT chassis, aspect-preserved
/// live/slideshow picture or console standby, scanlines, vignette, optional static burst, and
/// gentle auto-fading corner overlay).
pub fn paint_stage(c: &mut Canvas, text: &mut Text, snap: &StageSnapshot<'_>) {
    let zoom = snap.zoom.clamp(0.0, 1.0);
    let stage = zoom_rect(snap.anchor, (c.w, c.h), zoom);

    if zoom < 0.999 {
        let dim = (zoom * 228.0).round() as u8;
        c.fade(dim);
    } else {
        // Warm deep charcoal room surround (OLED friendly, zero distraction).
        c.clear(0x090807);
    }

    let retro = crate::font_style::get() == crate::font_style::FontStyle::Retro;
    let (sx, sy, sw, sh) = stage;
    let glass = stage_glass_rect(stage);
    let (gx, gy, gw, gh) = glass;

    // 1. Cozy native CRT TV bezel (never an upscaled low-res sprite).
    let outer_r = if retro { 0 } else { (sw.min(sh) / 36).clamp(8, 22) };
    let inner_r = if retro { 0 } else { (outer_r - 4).max(4) };
    let chassis_bg = 0x191614;
    let chassis_hi = 0x2b2621;
    let chassis_rim = 0x352f29;
    let recess = 0x0b0c0b;
    let tube_bg = 0x0e1210;

    if retro {
        c.rect(sx, sy, sw, sh, chassis_bg);
        c.frame(sx, sy, sw, sh, 2, chassis_rim);
        if sw > 8 && sh > 8 {
            c.frame(sx + 2, sy + 2, sw - 4, sh - 4, 2, chassis_hi);
        }
        c.rect(gx - 3, gy - 3, gw + 6, gh + 6, recess);
        c.rect(gx, gy, gw, gh, tube_bg);
    } else {
        c.round_rect(sx, sy, sw, sh, outer_r, chassis_rim);
        if sw > 4 && sh > 4 {
            c.round_rect(sx + 2, sy + 2, sw - 4, sh - 4, (outer_r - 2).max(2), chassis_bg);
        }
        if sw > 10 && sh > 10 {
            c.round_rect(gx - 4, gy - 4, gw + 8, gh + 8, (inner_r + 2).max(4), chassis_hi);
            c.round_rect(gx - 2, gy - 2, gw + 4, gh + 4, inner_r, recess);
        }
        c.round_rect(gx, gy, gw, gh, (inner_r - 2).max(2), tube_bg);
    }

    // Subtle warm green power LED tucked cleanly in the bottom-right chin of the TV bezel.
    let chin_h = (sy + sh) - (gy + gh);
    if chin_h >= 12 && sw >= 160 {
        let led_r = (chin_h / 6).clamp(2, 5);
        let led_cx = gx + gw - (led_r * 3).max(10);
        let led_cy = gy + gh + chin_h / 2;
        if retro {
            c.rect(led_cx - led_r - 1, led_cy - led_r - 1, led_r * 2 + 2, led_r * 2 + 2, 0x1e3822);
            c.rect(led_cx - led_r, led_cy - led_r, led_r * 2, led_r * 2, 0x5cc966);
        } else {
            c.disc(led_cx, led_cy, led_r + 2, 0x1d3821);
            c.disc(led_cx, led_cy, led_r, 0x62d06c);
        }
    }

    // 2. Game frame inside the CRT glass (aspect-preserved, never stretched).
    if let Some(live) = snap.live_pic {
        blit_pic_fitted(c, live, glass);
    } else if let Some(primary) = snap.primary_img {
        let swap = snap.swap_alpha.clamp(0.0, 1.0);
        match snap.secondary_img {
            Some(secondary) if swap >= 0.999 => blit_img_fitted(c, secondary, glass),
            Some(secondary) if swap > 0.001 => {
                blit_img_crossfade(c, primary, secondary, glass, (swap * 255.0).round() as u32);
            }
            _ => blit_img_fitted(c, primary, glass),
        }
    } else {
        paint_standby_glass(c, snap.system, glass);
    }

    // 3. Delicate native CRT finish: subtle scanlines + soft edge vignette + whisper-quiet corner glint.
    paint_crt_glass_finish(c, glass);

    // 4. Optional channel-switch CRT static burst (220 ms crossfade).
    if let Some(a) = snap.static_alpha.filter(|a| *a > 0.01) {
        paint_crt_static(c, glass, a, snap.static_seed);
    }

    // 5. Gentle auto-fading corner OSD (System badge + Title + Fav star + Button hints).
    if snap.osd_alpha > 0 && zoom >= 0.85 {
        paint_corner_osd(c, text, glass, snap, retro);
    }
}

fn fit_inside(src_w: i32, src_h: i32, dst: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let (dx, dy, dw, dh) = dst;
    if src_w <= 0 || src_h <= 0 || dw <= 0 || dh <= 0 {
        return dst;
    }
    let scale = (dw as f32 / src_w as f32).min(dh as f32 / src_h as f32);
    let rw = ((src_w as f32 * scale).round() as i32).clamp(1, dw);
    let rh = ((src_h as f32 * scale).round() as i32).clamp(1, dh);
    (dx + (dw - rw) / 2, dy + (dh - rh) / 2, rw, rh)
}

fn blit_img_fitted(c: &mut Canvas, img: &Image, glass: (i32, i32, i32, i32)) {
    let r = fit_inside(img.w as i32, img.h as i32, glass);
    c.blit_scaled(img, r.0, r.1, r.2, r.3);
}

fn blit_pic_fitted(c: &mut Canvas, pic: &Pic, glass: (i32, i32, i32, i32)) {
    if pic.w <= 0 || pic.h <= 0 || pic.px.is_empty() {
        return;
    }
    let r = fit_inside(pic.w, pic.h, glass);
    let img = Image {
        w: pic.w as u32,
        h: pic.h as u32,
        px: pic.px.iter().map(|p| *p & 0x00ff_ffff).collect(),
    };
    c.blit_scaled(&img, r.0, r.1, r.2, r.3);
}

fn blit_img_crossfade(c: &mut Canvas, from: &Image, to: &Image, glass: (i32, i32, i32, i32), t: u32) {
    let rf = fit_inside(from.w as i32, from.h as i32, glass);
    let rt = fit_inside(to.w as i32, to.h as i32, glass);
    let x0 = rf.0.min(rt.0).max(glass.0).max(0);
    let y0 = rf.1.min(rt.1).max(glass.1).max(0);
    let x1 = (rf.0 + rf.2).max(rt.0 + rt.2).min(glass.0 + glass.2).min(c.w);
    let y1 = (rf.1 + rf.3).max(rt.1 + rt.3).min(glass.1 + glass.3).min(c.h);
    let tube = 0x0e1210u32;
    let sample = |img: &Image, r: (i32, i32, i32, i32), x: i32, y: i32| -> u32 {
        if x < r.0 || y < r.1 || x >= r.0 + r.2 || y >= r.1 + r.3 || img.w == 0 || img.h == 0 {
            return tube;
        }
        let sx = (((x - r.0) as u64 * img.w as u64) / r.2.max(1) as u64).min(img.w as u64 - 1) as usize;
        let sy = (((y - r.1) as u64 * img.h as u64) / r.3.max(1) as u64).min(img.h as u64 - 1) as usize;
        img.px[sy * img.w as usize + sx] & 0x00ff_ffff
    };
    c.per_pixel(x0, x1, y0, y1, |x, y| {
        let a = sample(from, rf, x, y);
        let b = sample(to, rt, x, y);
        Some(mix(a, b, t))
    });
}

/// Warm cozy CRT standby screen when a game has no local Snap, Title, lastframe, or Cover.
fn paint_standby_glass(c: &mut Canvas, system: &str, glass: (i32, i32, i32, i32)) {
    let (gx, gy, gw, gh) = glass;
    let mut amounts = Vec::with_capacity(gh.max(0) as usize);
    for row in 0..gh.max(0) {
        let dy = ((row as f32 / gh.max(1) as f32) - 0.44).abs();
        let glow = ((1.0 - (dy * 1.9).min(1.0)) * 52.0).round() as u8;
        amounts.push(glow);
    }
    c.shade_rows(gx, gy, gw, 0x26201a, &amounts);

    // Subtle retro SMPTE-inspired warm amber/teal tuning accent bar in the upper-left corner.
    let bar_w = (gw / 18).clamp(8, 22);
    let bar_h = (gh / 48).clamp(4, 9);
    let bx = gx + (gw / 24).clamp(10, 26);
    let by = gy + (gh / 24).clamp(10, 26);
    for (i, col) in [0x6e5438, 0x526b5c, 0x45586e, 0x6b473e].iter().enumerate() {
        c.rect(bx + i as i32 * (bar_w + 3), by, bar_w, bar_h, *col);
    }

    // Center the console's crisp hardware sprite gently inside the glass.
    let shown = crate::insert_scene::scene_system(system);
    if let Some(sprite) = crate::system_art::get(shown).or_else(|| crate::system_art::get(system)) {
        if sprite.w > 0 && sprite.h > 0 {
            let max_w = (gw * 38 / 100).max(32);
            let max_h = (gh * 36 / 100).max(32);
            let fitted = sprite.fitted(max_w, max_h);
            let sx = gx + (gw - fitted.w as i32) / 2;
            let sy = gy + (gh - fitted.h as i32) * 44 / 100;
            c.blit_sprite(&fitted, sx, sy, 0);
        }
    }
}

/// Delicate horizontal CRT scanlines + soft tube edge vignette (fast, SIMD row operations).
fn paint_crt_glass_finish(c: &mut Canvas, glass: (i32, i32, i32, i32)) {
    let (gx, gy, gw, gh) = glass;
    if gw <= 4 || gh <= 4 {
        return;
    }
    let step = (c.n().max(1) * 2).max(2);
    let mut scan = Vec::with_capacity(gh as usize);
    for row in 0..gh {
        let on_line = (row % step) == 0;
        let edge_y = row.min(gh - 1 - row);
        let vig = if edge_y < 22 {
            ((22 - edge_y) * 46 / 22) as u8
        } else {
            0
        };
        let s = if on_line { 26u8 } else { 0u8 };
        scan.push(vig.saturating_add(s).min(90));
    }
    c.shade_rows(gx, gy, gw, 0x000000, &scan);

    // Soft vertical edge vignette along left & right tube edges.
    let side = (gw / 28).clamp(8, 28);
    for i in 0..side {
        let a = ((side - i) * 40 / side) as u8;
        c.darken_rect(gx + i, gy, 1, gh, a);
        c.darken_rect(gx + gw - 1 - i, gy, 1, gh, a);
    }
}

/// Lightweight deterministic CRT static snow burst for the 220 ms channel transition.
fn paint_crt_static(c: &mut Canvas, glass: (i32, i32, i32, i32), alpha: f32, seed: u64) {
    let (gx, gy, gw, gh) = glass;
    let strength = (alpha.clamp(0.0, 1.0) * 190.0).round() as u8;
    if strength < 4 || gw <= 4 || gh <= 4 {
        return;
    }
    let cell = (c.n().max(1) * 4).max(4);
    let mut h = seed ^ 0x9e37_79b9_7f4a_7c15;
    let band_y = gy + (((seed.wrapping_mul(37)) as i32).rem_euclid(gh.max(1)));
    let band_h = (gh / 10).clamp(8, 36);

    let mut y = gy;
    while y < gy + gh {
        let ch = cell.min(gy + gh - y);
        let in_band = y >= band_y && y < band_y + band_h;
        let mut x = gx;
        while x < gx + gw {
            let cw = cell.min(gx + gw - x);
            h = h.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let v = ((h >> 33) & 0xff) as u32;
            let lum = if in_band { (v / 2 + 120).min(245) } else { v };
            let col = (lum << 16) | (lum << 8) | lum;
            c.shade_rect(x, y, cw, ch, col, strength);
            x += cw;
        }
        y += ch;
    }
}

fn paint_corner_osd(
    c: &mut Canvas,
    text: &mut Text,
    glass: (i32, i32, i32, i32),
    snap: &StageSnapshot<'_>,
    retro: bool,
) {
    let (gx, gy, gw, gh) = glass;
    let a = snap.osd_alpha.min(255);
    if a == 0 || gw < 160 || gh < 120 {
        return;
    }

    let pad = (gw / 26).clamp(16, 36);
    let (dx, dy) = snap.osd_drift;

    // 1. Subtle top-right CRT channel badge (`CH 01` or `LIVE · CH 01`).
    let ch_num = ((snap.channel_number.saturating_sub(1)) % 99) + 1;
    let ch_text = if snap.is_live {
        format!("{} \u{00b7} CH {:02}", crate::i18n::tr(BADGE_LIVE), ch_num)
    } else {
        format!("CH {:02}", ch_num)
    };
    let ch_font = if gw <= 720 { 18u32 } else { 20u32 };
    let ch_tw = text.width_plain(Face::Body, ch_font, &ch_text);
    let ch_h = crate::type_scale::line(ch_font, 10).max(24);
    let ch_w = ch_tw + 20;
    let ch_x = (gx + gw - pad - ch_w + dx).clamp(gx + 8, gx + gw - ch_w - 8);
    let ch_y = (gy + pad * 2 / 3 + dy).clamp(gy + 8, gy + gh - ch_h - 8);
    let pill_alpha = (a * 165 / 255) as u8;
    c.shade_rect(ch_x, ch_y, ch_w, ch_h, 0x0a0d0b, pill_alpha);
    let ch_col = mix(0x101411, if snap.is_live { 0x7ee088 } else { 0xe6c88a }, a);
    let ch_base = ch_y + ch_h / 2 + crate::type_scale::mid(ch_font);
    text.draw_drawable(c, Face::Body, ch_font, ch_x + 10, ch_base, ch_col, &ch_text);
    if retro {
        c.frame(ch_x, ch_y, ch_w, ch_h, 1, mix(0x101411, 0x3b4a3e, a));
    }

    // 2. Bottom gradient scrim + Game Title + System badge + tiny button hints.
    let title_font = if gh <= 540 { 28u32 } else if gw <= 900 { 30u32 } else { 34u32 };
    let badge_font = if gh <= 540 { 18u32 } else { 20u32 };
    let hint_font = if gh <= 540 { 18u32 } else { 20u32 };

    let title_h = crate::type_scale::line(title_font, 10);
    let hint_h = crate::type_scale::line(hint_font, 10);
    let extra_banner = snap.fav_osd.is_some() || snap.unplayed_fallback;
    let banner_h = if extra_banner {
        crate::type_scale::line(badge_font, 12) + 8
    } else {
        0
    };

    let block_h = title_h + 10 + hint_h + banner_h;
    let scrim_h = (block_h + pad * 2 + 28).min(gh * 55 / 100);
    let scrim_y = gy + gh - scrim_h;

    let mut scrim = Vec::with_capacity(scrim_h.max(0) as usize);
    for i in 0..scrim_h.max(0) {
        let t = i as f32 / scrim_h.max(1) as f32;
        let curve = t * t * (2.0 - t);
        let amt = (curve * 212.0 * (a as f32 / 255.0)).round() as u8;
        scrim.push(amt);
    }
    c.shade_rows(gx, scrim_y, gw, 0x070606, &scrim);

    let left = (gx + pad + dx).clamp(gx + 10, gx + gw - 120);
    let right = (gx + gw - pad + dx).clamp(left + 100, gx + gw - 10);
    let avail_w = (right - left).max(80);
    let bottom_y = (gy + gh - (pad * 3 / 4).max(12) + dy).clamp(scrim_y + block_h, gy + gh - 8);

    // Optional calm banner above the title line: favourite toast or unplayed fallback note.
    let hint_top = bottom_y - hint_h;
    let title_top = hint_top - 8 - title_h;
    if let Some(fav) = snap.fav_osd {
        let label = crate::i18n::tr(fav.label());
        let star_r = (badge_font as i32 * 38 / 100).clamp(6, 12);
        let star_pad = if fav.starred { star_r * 2 + 8 } else { 0 };
        let fitted = text.fit_name(Face::Body, badge_font, &label, (avail_w - 20 - star_pad).max(32));
        let bw = (text.width_plain(Face::Body, badge_font, &fitted) + 20 + star_pad).min(avail_w);
        let bh = crate::type_scale::line(badge_font, 8).max(24);
        let by = (title_top - bh - 6).max(gy + 8);
        let bg = mix(0x0b0a09, if fav.starred { 0x3b2e12 } else { 0x24201c }, a);
        let fg = mix(0x0b0a09, if fav.starred { 0xf5cb5c } else { 0xe0d6c8 }, a);
        if retro {
            c.rect(left, by, bw, bh, bg);
            c.frame(left, by, bw, bh, 1, fg);
        } else {
            c.round_rect(left, by, bw, bh, (bh / 2).min(12), bg);
        }
        if fav.starred {
            paint_star_icon(c, left + 10 + star_r, by + bh / 2, star_r, fg);
        }
        let bbase = by + bh / 2 + crate::type_scale::mid(badge_font);
        text.draw_drawable(c, Face::Body, badge_font, left + 10 + star_pad, bbase, fg, &fitted);
    } else if snap.unplayed_fallback {
        let note = text.fit(Face::Body, badge_font, OSD_UNPLAYED_FALLBACK, avail_w);
        let nbase = (title_top - 8).max(gy + 20);
        let col = mix(0x0a0908, 0xcabca8, a);
        text.draw_drawable(c, Face::Body, badge_font, left, nbase, col, &note);
    }

    // Row 1: System pill badge + Game Title + gold favourite star.
    let sys_badge = short_system_badge(snap.system, snap.system_label);
    let badge_tw = text.width_plain(Face::Body, badge_font, &sys_badge);
    let badge_h = crate::type_scale::line(badge_font, 8).clamp(24, title_h);
    let badge_w = (badge_tw + 18).min(avail_w / 3);
    let badge_y = title_top + (title_h - badge_h) / 2;
    let badge_bg = mix(0x0c0b0a, 0x3a2d1d, a);
    let badge_border = mix(0x0c0b0a, 0xd9a452, a);
    let badge_fg = mix(0x0c0b0a, 0xf7e6c4, a);
    if retro {
        c.rect(left, badge_y, badge_w, badge_h, badge_bg);
        c.frame(left, badge_y, badge_w, badge_h, 1, badge_border);
    } else {
        c.round_rect(left, badge_y, badge_w, badge_h, 6, badge_border);
        if badge_w > 2 && badge_h > 2 {
            c.round_rect(left + 1, badge_y + 1, badge_w - 2, badge_h - 2, 5, badge_bg);
        }
    }
    let badge_fitted = text.fit_name(Face::Body, badge_font, &sys_badge, (badge_w - 10).max(12));
    let badge_fw = text.width_plain(Face::Body, badge_font, &badge_fitted);
    let badge_base = badge_y + badge_h / 2 + crate::type_scale::mid(badge_font);
    text.draw_drawable(
        c,
        Face::Body,
        badge_font,
        left + (badge_w - badge_fw) / 2,
        badge_base,
        badge_fg,
        &badge_fitted,
    );

    let title_x = left + badge_w + 12;
    let star_r = (title_font as i32 * 36 / 100).clamp(8, 15);
    let star_reserve = if snap.is_favourite { star_r * 2 + 12 } else { 0 };
    let title_avail = (right - title_x - star_reserve).max(40);
    let title_fitted = text.fit_name(Face::Title, title_font, snap.game_title, title_avail);
    let title_base = title_top + title_h / 2 + crate::type_scale::mid(title_font);
    let title_col = mix(0x0a0908, 0xf6f0e6, a);
    let shadow_col = mix(0x0a0908, 0x050404, a);
    text.draw_name(c, Face::Title, title_font, title_x + 1, title_base + 1, shadow_col, &title_fitted);
    let title_w = text.draw_name(c, Face::Title, title_font, title_x, title_base, title_col, &title_fitted);
    if snap.is_favourite {
        let star_col = mix(0x0a0908, 0xf2c14e, a);
        paint_star_icon(c, title_x + title_w + 10 + star_r, title_top + title_h / 2, star_r, star_col);
    }

    // Row 2: Subtle button hints (`A Play · X Favourite · < > Channel · B Back`), adapting cleanly to narrow/Large layouts.
    let fav_key = crate::button_prompts::shown("X");
    let full_hints = [
        (snap.confirm_key, crate::i18n::tr(HINT_PLAY)),
        (fav_key, crate::i18n::tr(HINT_FAVOURITE)),
        ("< >", crate::i18n::tr(HINT_CHANNEL)),
        (snap.cancel_key, crate::i18n::tr(HINT_BACK)),
    ];
    let compact_hints = [
        (snap.confirm_key, crate::i18n::tr(HINT_PLAY)),
        (fav_key, crate::i18n::tr(HINT_FAV)),
        ("< >", crate::i18n::tr(HINT_NEXT)),
        (snap.cancel_key, crate::i18n::tr(HINT_BACK)),
    ];
    let chosen = if measure_hint_row(text, hint_font, &full_hints) <= avail_w {
        &full_hints
    } else {
        &compact_hints
    };
    paint_hint_row(c, text, left, hint_top, avail_w, hint_h, hint_font, chosen, a, retro);
}

fn short_system_badge(system: &str, system_label: &str) -> String {
    match system.to_ascii_lowercase().as_str() {
        "gb" => "GB".into(),
        "gbc" => "GBC".into(),
        "gba" => "GBA".into(),
        "nes" => "NES".into(),
        "famicom" => "FC".into(),
        "snes" => "SNES".into(),
        "sfc" => "SFC".into(),
        "megadrive" => "MD".into(),
        "genesis" => "GEN".into(),
        "mastersystem" => "SMS".into(),
        "gamegear" => "GG".into(),
        "psx" | "ps1" => "PS1".into(),
        "ps2" => "PS2".into(),
        "n64" => "N64".into(),
        "nds" => "DS".into(),
        "3ds" => "3DS".into(),
        "psp" => "PSP".into(),
        "dreamcast" => "DC".into(),
        "saturn" => "SAT".into(),
        "gamecube" | "gc" => "GC".into(),
        "pcengine" | "tg16" => "PCE".into(),
        "neogeo" => "NEO".into(),
        "arcade" | "fbneo" | "mame" => "ARC".into(),
        "pico-8" => "P8".into(),
        _ => {
            let trimmed = system_label.trim();
            if !trimmed.is_empty() && trimmed.chars().count() <= 8 {
                trimmed.to_uppercase()
            } else {
                system.to_uppercase()
            }
        }
    }
}

fn hint_cap_w(text: &mut Text, font: u32, key: &str) -> i32 {
    let kw = text.width_plain(Face::Body, font, key);
    let min_w = crate::type_scale::line(font, 4).max(20);
    (kw + 12).max(min_w)
}

fn measure_hint_row(text: &mut Text, font: u32, hints: &[(&str, String)]) -> i32 {
    let sep_w = text.width_plain(Face::Body, font, " \u{00b7} ");
    let mut total = 0;
    for (i, (k, label)) in hints.iter().enumerate() {
        if i > 0 {
            total += sep_w;
        }
        total += hint_cap_w(text, font, k) + 6 + text.width_plain(Face::Body, font, label);
    }
    total
}

fn paint_hint_row(
    c: &mut Canvas,
    text: &mut Text,
    x0: i32,
    y0: i32,
    avail_w: i32,
    row_h: i32,
    font: u32,
    hints: &[(&str, String)],
    alpha: u32,
    retro: bool,
) {
    let base = y0 + row_h / 2 + crate::type_scale::mid(font);
    let cap_h = crate::type_scale::line(font, 4).clamp(18, row_h);
    let cap_y = y0 + (row_h - cap_h) / 2;
    let cap_bg = mix(0x0b0a09, 0x2c2722, alpha);
    let cap_border = mix(0x0b0a09, 0x62584d, alpha);
    let cap_fg = mix(0x0b0a09, 0xf2e9dc, alpha);
    let lbl_fg = mix(0x0b0a09, 0xcbc2b5, alpha);
    let dot_fg = mix(0x0b0a09, 0x7c7266, alpha);

    // If even the compact hints are wider than `avail_w` (e.g. very long translation at Large text on 640x480),
    // fall back to a cleanly fitted plain hint line so zero characters ever clip outside the glass.
    if measure_hint_row(text, font, hints) > avail_w {
        let joined = hints
            .iter()
            .map(|(k, l)| format!("{k} {l}"))
            .collect::<Vec<_>>()
            .join(" \u{00b7} ");
        let fitted = text.fit_name(Face::Body, font, &joined, avail_w);
        text.draw_drawable(c, Face::Body, font, x0, base, lbl_fg, &fitted);
        return;
    }

    let mut x = x0;
    let sep = " \u{00b7} ";
    let sep_w = text.width_plain(Face::Body, font, sep);
    for (i, (key, label)) in hints.iter().enumerate() {
        if i > 0 {
            text.draw_drawable(c, Face::Body, font, x, base, dot_fg, sep);
            x += sep_w;
        }
        let cw = hint_cap_w(text, font, key);
        if retro {
            c.rect(x, cap_y, cw, cap_h, cap_bg);
            c.frame(x, cap_y, cw, cap_h, 1, cap_border);
        } else {
            c.round_rect(x, cap_y, cw, cap_h, (cap_h / 3).clamp(4, 8), cap_border);
            if cw > 2 && cap_h > 2 {
                c.round_rect(x + 1, cap_y + 1, cw - 2, cap_h - 2, (cap_h / 3 - 1).clamp(3, 7), cap_bg);
            }
        }
        let kw = text.width_plain(Face::Body, font, key);
        text.draw_drawable(c, Face::Body, font, x + (cw - kw) / 2, base, cap_fg, key);
        x += cw + 6;
        let lw = text.draw_drawable(c, Face::Body, font, x, base, lbl_fg, label);
        x += lw;
    }
}

/// Crisp native 5-pointed star icon (works identically in Barlow and Retro with zero font glyph dependency).
fn paint_star_icon(c: &mut Canvas, cx: i32, cy: i32, r: i32, color: u32) {
    let r = r.max(4) as f32;
    let inner = r * 0.42;
    let mut verts = [(0.0f32, 0.0f32); 10];
    for i in 0..10 {
        let angle = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
        let rad = if i % 2 == 0 { r } else { inner };
        verts[i] = (cx as f32 + rad * angle.cos(), cy as f32 + rad * angle.sin());
    }
    let rad_i = r.ceil() as i32 + 1;
    let x0 = (cx - rad_i).max(0);
    let x1 = (cx + rad_i).min(c.w);
    let y0 = (cy - rad_i).max(0);
    let y1 = (cy + rad_i).min(c.h);
    c.per_pixel(x0, x1, y0, y1, |x, y| {
        let px = x as f32 + 0.5;
        let py = y as f32 + 0.5;
        let mut inside = false;
        let mut j = verts.len() - 1;
        for i in 0..verts.len() {
            let (xi, yi) = verts[i];
            let (xj, yj) = verts[j];
            if ((yi > py) != (yj > py)) && (px < (xj - xi) * (py - yi) / (yj - yi) + xi) {
                inside = !inside;
            }
            j = i;
        }
        inside.then_some(color)
    });
}
