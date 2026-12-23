//! The start of a game: pocket-ui's own insert scene (`pocket_ui::insert_scene`), hosted as the Android launcher hosts it.
//! The case opens on the game card, the cartridge leaves it and goes into the console's real slot (the console's rig:
//! its picture, the layers in front of the slot, its power light), a handheld's display lights up, then the fade. The
//! console's pictures are decoded when A is pressed and dropped with this (the game replaces the process right after).

use std::rc::Rc;
use std::time::Duration;

use pocket_ui::cabinet::FormFactor;
use pocket_ui::cabinet_art::Pic;
use pocket_ui::image::Image;
use pocket_ui::insert_rig as ir;
use pocket_ui::insert_scene::{self, Scene, Stage};
use pocket_ui::media::{self, Medium};
use pocket_ui::system_art::{self, Sprite};
use pocket_ui::text::Text;

use crate::art::{Art, Item};
use crate::tiles::{hash_tiles, tile_rects, tiles_of, TILE_H, TILE_W};

pub struct Insert {
    scene: Scene,
    stage: Stage,
    /// The console's plain picture, only for a system without a rig.
    sprite: Option<Sprite>,
    /// The game card as it was when A was pressed: what the scene plays over.
    backdrop: Backdrop,
    /// A sealed game's film: its two halves and where the case stands; dropped once `shrink_wrap::TEAR` has passed.
    tear: Option<((Pic, Pic), (i32, i32, i32, i32))>,
    /// Whether this scene started with a film tear (`scene_time` stays offset by `LEAD` even after `tear` is dropped).
    had_tear: bool,
    /// Playback speed factor so the full cozy scene finishes in ~0.9-1.0 s on handhelds that launch the emulator after.
    speed: f32,
    /// How dark the card was painted in the frame before (`keep`), when there was one: the card stays as it is once
    /// the dimming has run.
    last_keep: Option<u32>,
    /// The frames after the dimming, before the fade: what of the screen the scene holds (`Settled`).
    settled: Option<Settled>,
    /// The frame's tile hashes, kept between frames (no allocation per frame).
    scratch: Vec<[u32; 4]>,
    /// Whether this console plays the brief CRT warm-up flash after the insert fade (home consoles only; handhelds fade directly).
    crt_tail: bool,
    /// Wall-clock elapsed time at which the insert scene's own fade reaches 1.0 (start of any CRT tail).
    fade_end: Duration,
}

/// Most of the scene's frames change little: once the card is dimmed to its final level and before the fade, the
/// console stands still and only the medium, the case, a lid or a light move (on the Mini 4 to 9 per cent of the
/// screen). For those frames the screen's tiles (`crate::tiles`) that differ from the dimmed card are where the scene
/// is, and only they are put back to the card before the next frame is painted; the tiles that differ from the frame
/// before are all that goes to the framebuffer.
struct Settled {
    keep: u32,
    /// The canvas's size the hashes are for.
    size: (usize, usize),
    /// Per tile: the hash of the dimmed card alone.
    card: Vec<[u32; 4]>,
    /// Per tile: the hash of the frame painted last.
    last: Vec<[u32; 4]>,
    /// Per tile: the last frame differs from the dimmed card there.
    scene: Vec<bool>,
    /// Where each row of the card starts in the backdrop's runs.
    rows: Vec<u32>,
}

/// Playback speed for `system`/`kind`: keeps every beat of the cozy mechanism (plus the brief CRT warm-up tail on home
/// consoles) while finishing in ~0.90-1.05 s total.
pub fn speed_for(system: &str, kind: media::Game) -> f32 {
    if ir::turns_back(system, kind) {
        1.95
    } else if crate::parity::has_crt_tail(system) {
        1.92
    } else {
        1.65
    }
}

/// pocket-ui's playful starts (each console's own mechanism) are an extra of the big shelf; the mini always has them.
pub fn enable() {
    let mut x = pocket_ui::cozy_extras::get();
    x.set(pocket_ui::cozy_extras::Extra::Playful, true);
    pocket_ui::cozy_extras::set(x);
    pocket_ui::motion::set_cozy(true);
    // The mini shows a console's rig only in the start: its pixel-art rigs load just the frames the start draws.
    insert_scene::set_start_only(true);
}

impl Insert {
    /// `front` stands at `from` on the card (`backdrop`, `w` x `h`: `Backdrop::new` of the card as painted).
    /// `cover` is the cover image already decoded once for `front`, reused for the cartridge label and dropped before
    /// loading the console rig so peak memory never rises.
    #[allow(clippy::too_many_arguments)]
    pub fn new(text: &mut Text, art: &mut Art, item: &Item, front: Rc<Pic>, cover: Option<Image>, from: (i32, i32, i32, i32), backdrop: Backdrop, (w, h): (i32, i32), tear: Option<(Pic, Pic)>) -> Insert {
        // The cases' templates the library keeps for browsing go: the scene's case is made, and nothing else is.
        media::forget_templates();
        let system = item.system.as_str();
        let rom = item.path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let kind = if system == "snes" && pocket_ui::region_pairs::snes_us_look() {
            media::Game::SnesUs
        } else {
            media::Game::of(system, rom)
        };
        let medium = Medium::of(system);
        let look = art.look(item, medium);
        let rig_files = ir::files(system, kind);
        // v0.11.0's pixel-art rig where the console has one (the Game Boys, GBA and SP, NES and Famicom, both SNES, Mega
        // Drive, Master System, Game Gear, PC Engine, PlayStation), else its photo rig as in pocket-ui.
        let rig = rig_files.as_ref().and_then(|f| staged(f, kind));
        let pixel = rig_files.as_ref().is_some_and(is_pixel);
        drop(rig_files);
        let base = rig.map_or((300, 200), |(_, b)| b);
        let (whole, stage) = insert_scene::phone_stage(rig.as_ref().map(|(r, _)| r), base, (w, h));
        // pocket-ui never draws a console under 2 screen pixels per art pixel; on 560 lines a tall handheld (the Game
        // Boy) would then reach past the screen's top with its cartridge. The mini scales it down to fit: a pixel-art rig
        // by whole screen pixels per art pixel, so every art pixel stays a sharp square; a photo rig by a fraction.
        let blocks = rig.as_ref().map_or(whole as f32, |(r, b)| {
            let fit = fit_blocks(r, *b, (w, h));
            if pixel { whole_blocks(fit) } else { fit }.min(whole as f32)
        });
        let k = blocks / ir::SCALE;
        let stage = if blocks < whole as f32 { Stage { floor: floor_for(rig.as_ref().map(|(r, _)| r), base, blocks, h, k), k } } else { stage };
        let mut scene = Scene {
            system: system.to_string(),
            ff: FormFactor::of(system),
            medium,
            look,
            title: item.title.clone(),
            kind,
            has_cover: item.cover.is_some(),
            front,
            from,
            game: None,
            game_back: None,
            cozy: true,
            at_drive: None,
            rig: None,
            rig_asked: false,
            home: None,
            power_on: insert_scene::power_on_light(system, true, true, true),
            plain_lit: None,
            plain_foot: None,
            plain_shadow: None,
            tucked: Vec::new(),
            tuck_p: None,
        };
        // The medium first, then the console: making the medium needs its cover decoded and a few pictures of its size
        // for a moment, which are gone again before the console's pictures come. Its size needs the console's seat at
        // the console's scale (`blocks`, as `Rigged::scale`); without a console after all, it is made again as without.
        let beside = kind.size_beside(medium, from.3).1;
        let made_for = (rig.as_ref().map_or(0, |(r, _)| r.seated_h(blocks)), 360.0 * k);
        let game = medium_pic_with(text, item, kind, look, beside, made_for, k, cover.as_ref());
        // Drop the cover image and any template/font cache before decoding the console rig.
        drop(cover);
        media::forget_templates();
        pocket_ui::tape_label::forget_cache();
        crate::trim_heap();
        scene.load_rig_scaled(blocks);
        // The library keeps the last rigs for a host that starts games again and again; the mini starts one, and the
        // scene's rig goes with the scene (after a start that did not happen, nothing of it stays).
        insert_scene::forget_rigs();
        if let Some(px) = scene.rig.as_mut().and_then(Rc::get_mut).and_then(|r| r.pixel.as_mut()) {
            slim(px, kind);
        }
        // The plain picture only where there is no rig (one console picture in memory, not two).
        let sprite = if scene.rig.is_some() {
            None
        } else {
            system_art::get(system).or_else(|| system_art::get(insert_scene::STAND_IN)).map(|s| s.fitted((560.0 * k) as i32, (330.0 * k) as i32))
        };
        let floor = if scene.rig.is_some() {
            stage.floor
        } else {
            let sh = sprite.as_ref().map_or((120.0 * k) as i32, |s| s.h as i32);
            (h - (insert_scene::HANDHELD_FLOOR_GAP as f32 * k) as i32).max(sh + (26.0 * k) as i32).min(h)
        };
        let wanted = (scene.rig.as_ref().map_or(0, |r| seated_h(r, kind)), sprite.as_ref().map_or(360.0 * k, |s| s.w as f32));
        let game = if wanted == made_for { game } else { medium_pic(text, art, item, kind, look, beside, wanted, k) };
        // As the shelf sets it (`Scene::set_game_picture`: the Famicom's own short cartridge).
        if let Some(game) = game {
            scene.set_game_picture(Rc::new(game));
        }
        if scene.game.is_none() {
            scene.rig = None;
        }
        let had_tear = tear.is_some();
        let speed = speed_for(system, kind);
        let crt_tail = crate::parity::has_crt_tail(system);
        let fade_end = find_fade_end(&scene, had_tear, speed);
        Insert { scene, stage: Stage { floor, k }, sprite, backdrop, tear: tear.map(|t| (t, from)), had_tear, speed, crt_tail, fade_end, last_keep: None, settled: None, scratch: Vec::new() }
    }

    /// Wall-clock duration at which the insert fade completes and the optional CRT warm-up tail starts.
    pub fn fade_end(&self) -> Duration {
        self.fade_end
    }

    /// Total wall-clock duration of the insert animation (fade plus optional home-console CRT warm-up tail).
    pub fn duration(&self) -> Duration {
        self.fade_end + self.crt_len()
    }

    /// Time-based animation progress (`elapsed / duration`) clamped to `0.0..=1.0`, independent of frame rate.
    pub fn progress(&self, elapsed: Duration) -> f32 {
        let total = self.duration().as_secs_f32();
        if total <= 0.0 {
            1.0
        } else {
            (elapsed.as_secs_f32() / total).clamp(0.0, 1.0)
        }
    }

    /// Whether this launch plays the home-console CRT warm-up tail (`false` for handhelds).
    pub fn has_crt_tail(&self) -> bool {
        self.crt_tail
    }

    /// Duration of the optional CRT warm-up tail (`CRT_TAIL_MS` for home consoles, 0 for handhelds).
    fn crt_len(&self) -> Duration {
        if self.crt_tail { Duration::from_millis(crate::parity::CRT_TAIL_MS) } else { Duration::ZERO }
    }

    /// The scene's own time: after the film's lead when there is one, scaled by `speed`.
    fn scene_time(&self, elapsed: Duration) -> Duration {
        scene_time_for(elapsed, self.had_tear, self.speed)
    }

    /// A frame painted from nothing (`paint_frame` without a kept canvas).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn paint(&mut self, c: &mut pocket_ui::gfx::Canvas, elapsed: Duration) {
        self.paint_frame(c, elapsed, false);
    }

    /// The frame `elapsed` after A, every pixel of `c` as `paint` makes it. `kept`: `c` still holds the frame this
    /// scene painted last; then a settled frame (`Settled`) puts back only the tiles the scene was in and paints the
    /// scene over them, and the rectangles `(x, y, w, h)` that changed are returned (`None`: the whole screen).
    pub fn paint_frame(&mut self, c: &mut pocket_ui::gfx::Canvas, elapsed: Duration, kept: bool) -> Option<Vec<(i32, i32, i32, i32)>> {
        if self.done(elapsed) {
            c.clear(0);
            self.last_keep = None;
            self.settled = None;
            return None;
        }
        if self.crt_tail && elapsed >= self.fade_end {
            // The tail clears the screen itself and owns every pixel: nothing of the settled scene is kept.
            self.last_keep = None;
            self.settled = None;
            crate::parity::paint_crt_tail(c, elapsed - self.fade_end);
            return None;
        }
        let t = self.scene_time(elapsed);
        let keep = 256 - (pocket_ui::cabinet::insert_at(t, true).dim * 256.0) as u32;
        // The veil as `Scene::veil` lays it: nothing while it is 0.
        let veiled = (self.scene.fade_at(t) * 255.0) as u8 > 0;
        let still = !veiled && self.last_keep == Some(keep);
        self.last_keep = Some(keep);
        let size = (c.w as usize, c.h as usize);
        if let Some(mut st) = self.settled.take() {
            if kept && still && st.keep == keep && st.size == size {
                self.backdrop.restore_dimmed_tiles(c.pixels_mut(), keep, &st.scene, &st.rows);
                self.paint_over_the_card(c, elapsed, false);
                let mut now = std::mem::take(&mut self.scratch);
                hash_tiles(c.pixels(), size.0, size.1, &mut now);
                let rects = tile_rects(|i| now[i] != st.last[i], size);
                for (i, h) in now.iter().enumerate() {
                    st.scene[i] = *h != st.card[i];
                }
                self.scratch = std::mem::replace(&mut st.last, now);
                self.settled = Some(st);
                return Some(rects);
            }
        }
        self.backdrop.restore_dimmed(c.pixels_mut(), keep);
        if still && c.n() == 1 {
            // The card has its final darkness: what it is in each tile, before the scene comes over it.
            let mut card = Vec::new();
            hash_tiles(c.pixels(), size.0, size.1, &mut card);
            self.paint_over_the_card(c, elapsed, false);
            let mut last = Vec::new();
            hash_tiles(c.pixels(), size.0, size.1, &mut last);
            let scene = last.iter().zip(&card).map(|(a, b)| a != b).collect();
            self.settled = Some(Settled { keep, size, card, last, scene, rows: self.backdrop.row_starts() });
        } else {
            self.paint_over_the_card(c, elapsed, false);
        }
        None
    }

    /// The scene, its film and its fade over the card already in `c`.
    fn paint_over_the_card(&mut self, c: &mut pocket_ui::gfx::Canvas, elapsed: Duration, apply_dim: bool) {
        let t = self.scene_time(elapsed);
        if apply_dim {
            self.scene.paint(c, t, self.sprite.as_ref(), self.stage);
        } else {
            self.scene.paint_dimmed(c, t, self.sprite.as_ref(), self.stage);
        }
        if let Some(((a, b), rect)) = &self.tear {
            let secs = elapsed.as_secs_f32();
            if secs < pocket_ui::shrink_wrap::TEAR.as_secs_f32() {
                pocket_ui::shrink_wrap::paint_piece(c, a, pocket_ui::shrink_wrap::piece(secs, true), *rect);
                pocket_ui::shrink_wrap::paint_piece(c, b, pocket_ui::shrink_wrap::piece(secs, false), *rect);
            } else {
                self.tear = None;
            }
        }
        self.scene.veil(c, self.scene.fade_at(t));
    }

    /// The fade (and home-console CRT warm-up tail, if any) has run: the game comes.
    pub fn done(&self, elapsed: Duration) -> bool {
        elapsed >= self.fade_end + self.crt_len()
    }

    /// The film is still tearing.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn tearing(&self, elapsed: Duration) -> bool {
        self.tear.is_some() && elapsed < pocket_ui::shrink_wrap::TEAR
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn has_rig(&self) -> bool {
        self.scene.rig.is_some()
    }

    /// A frame as it was painted with the whole card kept: `card` copied in, then the scene over it.
    #[cfg(test)]
    pub fn paint_over_a_full_copy(&mut self, c: &mut pocket_ui::gfx::Canvas, card: &[u32], elapsed: Duration) {
        if self.done(elapsed) {
            c.clear(0);
            return;
        }
        if self.crt_tail && elapsed >= self.fade_end {
            crate::parity::paint_crt_tail(c, elapsed - self.fade_end);
            return;
        }
        c.pixels_mut().copy_from_slice(card);
        self.paint_over_the_card(c, elapsed, true);
    }

    /// The scene's medium is the one made with the console loaded first (the order before the medium went first).
    #[cfg(test)]
    pub fn medium_as_after_the_console(&self, text: &mut Text, art: &mut Art, item: &Item) -> bool {
        let k = self.stage.k;
        let seated = self.scene.rig.as_ref().map_or(0, |r| seated_h(r, self.scene.kind));
        let sw = self.sprite.as_ref().map_or(360.0 * k, |s| s.w as f32);
        let beside = self.scene.kind.size_beside(self.scene.medium, self.scene.from.3).1;
        let again = medium_pic(text, art, item, self.scene.kind, self.scene.look, beside, (seated, sw), k);
        match (&self.scene.game, again) {
            (Some(a), Some(b)) => (a.w, a.h) == (b.w, b.h) && a.px == b.px,
            (None, None) => true,
            _ => false,
        }
    }

    /// The console's scale (screen pixels per pixel of its art), when it has a rig.
    #[cfg(test)]
    pub fn rig_scale(&self) -> Option<f32> {
        self.scene.rig.as_ref().map(|r| r.scale)
    }

    /// The bytes the card is kept in.
    #[cfg(test)]
    pub fn backdrop_bytes(&self) -> usize {
        self.backdrop.bytes()
    }
}

fn scene_time_for(elapsed: Duration, had_tear: bool, speed: f32) -> Duration {
    let base = if had_tear {
        elapsed.saturating_sub(pocket_ui::shrink_wrap::LEAD)
    } else {
        elapsed
    };
    base.mul_f32(speed)
}

/// Binary-searches the exact wall-clock millisecond where `scene.fade_at(scene_time(t))` reaches 1.0.
fn find_fade_end(scene: &Scene, had_tear: bool, speed: f32) -> Duration {
    let (mut lo, mut hi) = (0u64, 5000u64);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if scene.fade_at(scene_time_for(Duration::from_millis(mid), had_tear, speed)) >= 1.0 {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    Duration::from_millis(lo)
}

/// The game card as it was when A was pressed, what the scene plays over, kept small: row by row, runs of one colour,
/// runs the same as the row above, and the rest as it is (the case's picture, the letters' edges). The card page is
/// mostly flat colour, so this is a fraction of a full copy, and `restore` puts it back with fills and copies (each
/// run one `fill` or one `copy`), as fast as copying the whole picture.
pub struct Backdrop {
    w: usize,
    len: usize,
    /// The runs, one after the other: a word with the kind in its top two bits and the length in pixels below, then
    /// one colour (`FILL`), nothing (`UP`) or the pixels themselves (`AS_IS`). No run goes past its row.
    ops: Vec<u32>,
}

const FILL: u32 = 0;
const UP: u32 = 1 << 30;
const AS_IS: u32 = 2 << 30;
const LEN: u32 = (1 << 30) - 1;
/// Shorter runs stay in the pixels kept as they are. Every run is one step of `restore`; with runs of 16 pixels and
/// more the card comes back faster than one copy of it, at a few per cent more bytes than with runs of 3 (where
/// shaded edges made `restore` up to three times slower than the copy).
const MIN_RUN: usize = 16;

impl Backdrop {
    /// `px`, rows of `w` pixels.
    pub fn new(px: &[u32], w: usize) -> Backdrop {
        assert!(w > 0 && px.len() % w == 0, "whole rows");
        let mut ops = Vec::new();
        let as_is = |ops: &mut Vec<u32>, run: &[u32]| {
            if !run.is_empty() {
                ops.push(AS_IS | run.len() as u32);
                ops.extend_from_slice(run);
            }
        };
        for (y, row) in px.chunks_exact(w).enumerate() {
            let above = y.checked_sub(1).map(|a| &px[a * w..y * w]);
            let (mut x, mut kept) = (0, 0);
            while x + MIN_RUN <= w {
                let c = row[x];
                let same = if row[x + MIN_RUN - 1] == c {
                    row[x..].iter().take_while(|&&p| p == c).count()
                } else {
                    0
                };
                let up = match above {
                    Some(a) if c == a[x] && row[x + MIN_RUN - 1] == a[x + MIN_RUN - 1] => {
                        row[x..].iter().zip(&a[x..]).take_while(|(p, q)| p == q).count()
                    }
                    _ => 0,
                };
                if same.max(up) < MIN_RUN {
                    x += 1;
                    continue;
                }
                as_is(&mut ops, &row[kept..x]);
                if up >= same {
                    ops.push(UP | up as u32);
                    x += up;
                } else {
                    ops.push(FILL | same as u32);
                    ops.push(c);
                    x += same;
                }
                kept = x;
            }
            as_is(&mut ops, &row[kept..]);
        }
        ops.shrink_to_fit();
        Backdrop { w, len: px.len(), ops }
    }

    /// The picture back in `dst` (as many pixels as it had).
    pub fn restore(&self, dst: &mut [u32]) {
        assert_eq!(dst.len(), self.len, "the picture's size");
        let (mut at, mut i) = (0, 0);
        while i < self.ops.len() {
            let (kind, n) = (self.ops[i] & !LEN, (self.ops[i] & LEN) as usize);
            i += 1;
            match kind {
                FILL => {
                    dst[at..at + n].fill(self.ops[i]);
                    i += 1;
                }
                UP => dst.copy_within(at - self.w..at - self.w + n, at),
                _ => {
                    dst[at..at + n].copy_from_slice(&self.ops[i..i + n]);
                    i += n;
                }
            }
            at += n;
        }
    }

    /// The picture back in `dst`, dimmed to `keep`/256 in a single pass (bit-exact with `restore` + `art::dim`,
    /// avoiding a second full-screen read/write on every insert frame).
    pub fn restore_dimmed(&self, dst: &mut [u32], keep: u32) {
        if keep >= 256 {
            self.restore(dst);
            return;
        }
        assert_eq!(dst.len(), self.len, "the picture's size");
        if keep == 0 {
            dst.fill(0);
            return;
        }
        let (mut at, mut i) = (0, 0);
        while i < self.ops.len() {
            let (kind, n) = (self.ops[i] & !LEN, (self.ops[i] & LEN) as usize);
            i += 1;
            match kind {
                FILL => {
                    let mut col = [self.ops[i]];
                    pocket_ui::gfx::shade_u32_run(&mut col, keep);
                    dst[at..at + n].fill(col[0]);
                    i += 1;
                }
                UP => dst.copy_within(at - self.w..at - self.w + n, at),
                _ => {
                    pocket_ui::gfx::copy_shaded_run(&mut dst[at..at + n], &self.ops[i..i + n], keep);
                    i += n;
                }
            }
            at += n;
        }
    }

    /// Where each row starts in `ops` (the index of its first run).
    fn row_starts(&self) -> Vec<u32> {
        let rows = self.len / self.w;
        let mut out = Vec::with_capacity(rows);
        let (mut at, mut i) = (0, 0);
        while i < self.ops.len() {
            if at % self.w == 0 {
                out.push(i as u32);
            }
            let (kind, n) = (self.ops[i] & !LEN, (self.ops[i] & LEN) as usize);
            i += 1 + match kind {
                FILL => 1,
                UP => 0,
                _ => n,
            };
            at += n;
        }
        out
    }

    /// `restore_dimmed` of the tiles marked in `tiles` only (`TILE_W` x `TILE_H`, row by row as `tiles_of` counts
    /// them), the same pixels there; the rest of `dst` is left as it is. `rows`: `row_starts`. Runs that repeat the row
    /// above copy it from `dst`, which holds the card there too: either put back just before (the rows go top down) or a
    /// tile without the scene in it.
    fn restore_dimmed_tiles(&self, dst: &mut [u32], keep: u32, tiles: &[bool], rows: &[u32]) {
        assert_eq!(dst.len(), self.len, "the picture's size");
        let (w, h) = (self.w, self.len / self.w);
        let (tx, _) = tiles_of(w, h);
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for y in 0..h {
            if y % TILE_H == 0 {
                spans.clear();
                let line = &tiles[(y / TILE_H) * tx..][..tx];
                let mut c = 0;
                while c < tx {
                    if line[c] {
                        let c0 = c;
                        while c < tx && line[c] {
                            c += 1;
                        }
                        spans.push((c0 * TILE_W, (c * TILE_W).min(w)));
                    } else {
                        c += 1;
                    }
                }
            }
            if spans.is_empty() {
                continue;
            }
            let row = y * w;
            if keep == 0 {
                for &(a, b) in &spans {
                    dst[row + a..row + b].fill(0);
                }
                continue;
            }
            let (mut x, mut i) = (0, rows[y] as usize);
            let mut s = 0;
            while x < w && s < spans.len() {
                let (kind, n) = (self.ops[i] & !LEN, (self.ops[i] & LEN) as usize);
                i += 1;
                let end = x + n;
                // The spans this run reaches, each cut to the run.
                let mut k = s;
                while k < spans.len() && spans[k].0 < end {
                    let (a, b) = (spans[k].0.max(x), spans[k].1.min(end));
                    if a < b {
                        let d = &mut dst[row + a..row + b];
                        match kind {
                            FILL => {
                                let mut col = [self.ops[i]];
                                if keep < 256 {
                                    pocket_ui::gfx::shade_u32_run(&mut col, keep);
                                }
                                d.fill(col[0]);
                            }
                            UP => dst.copy_within(row - w + a..row - w + b, row + a),
                            _ => {
                                let src = &self.ops[i + (a - x)..i + (b - x)];
                                if keep < 256 {
                                    pocket_ui::gfx::copy_shaded_run(d, src, keep);
                                } else {
                                    d.copy_from_slice(src);
                                }
                            }
                        }
                    }
                    if spans[k].1 <= end {
                        k += 1;
                    } else {
                        break;
                    }
                }
                s = k;
                i += match kind {
                    FILL => 1,
                    UP => 0,
                    _ => n,
                };
                x = end;
            }
        }
    }

    /// The picture back in `dst`, faded towards black by `dark` (0..=255) in a single pass (bit-exact with `restore`
    /// + `mix_run(dst, 0, dark)` for the eject transition).
    pub fn restore_faded(&self, dst: &mut [u32], dark: u32) {
        if dark == 0 {
            self.restore(dst);
            return;
        }
        assert_eq!(dst.len(), self.len, "the picture's size");
        if dark >= 255 {
            dst.fill(0);
            return;
        }
        let (mut at, mut i) = (0, 0);
        while i < self.ops.len() {
            let (kind, n) = (self.ops[i] & !LEN, (self.ops[i] & LEN) as usize);
            i += 1;
            match kind {
                FILL => {
                    let mut col = [self.ops[i]];
                    pocket_ui::gfx::mix_run(&mut col, 0, dark);
                    dst[at..at + n].fill(col[0]);
                    i += 1;
                }
                UP => dst.copy_within(at - self.w..at - self.w + n, at),
                _ => {
                    dst[at..at + n].copy_from_slice(&self.ops[i..i + n]);
                    pocket_ui::gfx::mix_run(&mut dst[at..at + n], 0, dark);
                    i += n;
                }
            }
            at += n;
        }
    }

    /// What it keeps, in bytes.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.ops.capacity() * 4
    }
}

/// For the test that nothing goes through the console: the medium painted one colour, each frame of its way (from beside
/// the case to over its slot, `fly` < 1) and the first frames over the slot, painted as it is and once more without the
/// console's pictures (its body and the layer over its slot). Gives (ms, fly, pixels of the medium the console hides).
#[cfg(test)]
impl Insert {
    pub fn hidden_by_the_console(&mut self, (w, h): (i32, i32)) -> Vec<(u64, f32, usize)> {
        const MARK: u32 = 0xffff_00ff;
        let g = self.scene.game.clone().expect("a medium");
        self.scene.game = Some(Rc::new(Pic::new(g.w, g.h, MARK)));
        self.scene.game_back = None;
        let rig = self.scene.rig.clone().expect("a rig");
        let clear = |p: &Pic| Pic::new(p.w, p.h, 0);
        let bare = Rc::new(insert_scene::Rigged {
            base: clear(&rig.base),
            over: rig.over.as_ref().map(clear),
            edge: Default::default(),
            seen: Default::default(),
            ..(*rig).clone()
        });
        // How much of the medium's colour is seen, in pixels: a pixel of it mixed with the console's counts by its share.
        let marked = |b: &[u32]| {
            b.iter()
                .map(|&p| {
                    let (r, g, b) = (((p >> 16) & 255) as i32, ((p >> 8) & 255) as i32, (p & 255) as i32);
                    if (r - b).abs() < 24 { (r.min(b) - g).max(0) } else { 0 }
                })
                .sum::<i32>() as usize
                / 255
        };
        let back = self.scene.power_on.is_some() && rig.front_lit.is_some();
        let mut buf = vec![0u32; (w * h) as usize];
        let mut out = Vec::new();
        let mut over_slot = 0;
        for ms in (0..4000u64).step_by(10) {
            // Sample every 10 ms of scene time so the smoothness check is invariant to playback speed.
            let t = Duration::from_secs_f32((ms as f32 / 1000.0) / self.speed);
            let pose = ir::pose_of(rig.rig.kind(), self.scene_time(t), back);
            if pose.fly <= 0.0 {
                continue;
            }
            if pose.fly >= 1.0 {
                over_slot += 1;
                if over_slot > 3 {
                    break;
                }
            }
            self.scene.rig = Some(rig.clone());
            self.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, w as u32, h as u32), t);
            let seen = marked(&buf);
            if let (Ok(dir), true) = (std::env::var("THROUGH_DUMP"), ms % 50 == 0) {
                let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
                ppm.extend(buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]));
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(format!("{dir}/{}-{ms}.ppm", self.scene.system), ppm);
            }
            self.scene.rig = Some(bare.clone());
            self.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, w as u32, h as u32), t);
            let whole = marked(&buf);
            out.push((ms, pose.fly, whole.saturating_sub(seen)));
        }
        self.scene.rig = Some(rig);
        out
    }
}

/// The game's medium for the scene: its cartridge, card or tape `beside` high at least (as beside the case) and at
/// least `seated` (as the console's slot takes it), or its disc (also as wide as the drive's opening for a console
/// picture `sw` wide). The cover is decoded for it and let go.
#[allow(clippy::too_many_arguments)]
fn medium_pic(text: &mut Text, art: &mut Art, item: &Item, kind: media::Game, look: pocket_ui::cabinet_art::Look, beside: i32, (seated, sw): (i32, f32), k: f32) -> Option<Pic> {
    let cover = art.cover_image(item);
    medium_pic_with(text, item, kind, look, beside, (seated, sw), k, cover.as_ref())
}

#[allow(clippy::too_many_arguments)]
fn medium_pic_with(text: &mut Text, item: &Item, kind: media::Game, look: pocket_ui::cabinet_art::Look, beside: i32, (seated, sw): (i32, f32), k: f32, cover: Option<&Image>) -> Option<Pic> {
    if kind.is_round() {
        let disc_h = beside.max(2 * insert_scene::over_drive(kind, sw, k) as i32).max(seated);
        Some(media::disc_pic(text, media::DiscKind::of(&item.system), disc_h, look, &item.title, cover))
    } else {
        media::game_pic(text, kind, beside.max(seated), look, &item.title, cover, None)
    }
}

/// Half the width and the height a start needs, in art pixels: the console, and the medium over its seat's hover (as
/// `insert_scene::phone_extent`).
fn extent(rig: &ir::Rig, (bw, bh): (i32, i32)) -> (f32, f32) {
    let (bw, bh) = (bw as f32, bh as f32);
    let s = rig.seat;
    let (ru, rv) = (s.u.0.hypot(s.u.1), s.v.0.hypot(s.v.1));
    (((s.hover.0 - bw / 2.0).abs() + ru).max(bw / 2.0), bh - (s.hover.1 - rv).min(0.0))
}

/// Screen pixels per art pixel so the console and its medium over it fit `w` x `h` with the floor's gap under them.
fn fit_blocks(rig: &ir::Rig, base: (i32, i32), (w, h): (i32, i32)) -> f32 {
    let (half, tall) = extent(rig, base);
    let gap = (insert_scene::HANDHELD_FLOOR_GAP + 10) as f32 / ir::SCALE;
    let across = (w - 32) as f32 / (2.0 * half);
    let down = (h - 16 - 8) as f32 / (tall + gap);
    across.min(down).max(1.0)
}

/// The floor for `blocks` (as `insert_scene::phone_floor`, at a fractional scale).
fn floor_for(rig: Option<&ir::Rig>, base: (i32, i32), blocks: f32, h: i32, k: f32) -> i32 {
    let tall = rig.map_or(base.1 as f32, |r| extent(r, base).1);
    let gap = (insert_scene::HANDHELD_FLOOR_GAP as f32 * k) as i32;
    (h - gap).max(16 + (tall * blocks) as i32 + (10.0 * k) as i32).min(h)
}

/// The rig as the scene stages it: a pixel-art rig's closed frame gives its size and its own seat where the medium
/// waits and goes in (`Rigged::flight_rig`, in the frames' pixels); a photo rig its base and seat.
fn staged(f: &ir::Files, game: media::Game) -> Option<(ir::Rig, (i32, i32))> {
    let mut rig = f.rig;
    match (rig.pixel_rig, f.pixel_frames.as_ref()) {
        (Some(spec), Some(frames)) => {
            rig.seat = spec.flight_seat(game, rig.kind());
            Some((rig, png_size(&frames.closed)?))
        }
        _ => Some((rig, png_size(&f.base)?)),
    }
}

/// Whether the scene draws `f` from its pixel-art frames (`insert_scene::Rigged::of_files`).
fn is_pixel(f: &ir::Files) -> bool {
    f.rig.pixel_rig.is_some() && f.pixel_frames.is_some()
}

/// A pixel-art rig at whole screen pixels per art pixel (never under one): a fraction would draw some art pixels a
/// screen pixel wider than their neighbours. A hair under a whole number is that number (the fit's float arithmetic).
fn whole_blocks(fit: f32) -> f32 {
    (fit + 0.01).floor().max(1.0)
}

/// The seated medium's height on `r` (`Rig::seated_h`) by the seat the scene flies it to (`staged`).
fn seated_h(r: &insert_scene::Rigged, game: media::Game) -> i32 {
    let mut rig = r.rig;
    if let Some(px) = &r.pixel {
        rig.seat = px.spec.flight_seat(game, rig.kind());
    }
    rig.seated_h(r.scale)
}

/// A pixel-art rig down to the frames the start draws (`insert_scene`'s pixel modes): a slot feed (the Game Boys,
/// GBA, Game Gear, PC Engine) only its closed frame, the base, and its powered frame only for a disc; a cartridge seat
/// (SNES, Mega Drive, Master System, Famicom) its closed, half-open and seated frames, the open and powered ones
/// already in the seated one. The others go at once (a GBA's three spare frames are 1.6 MiB at 2x). A frame that goes
/// keeps its size, not its pixels: the display's glow reads the open frame's width.
fn slim(px: &mut insert_scene::PixelRigPics, kind: media::Game) {
    let gone = |p: &Pic| Pic::of(p.w, p.h, Vec::new());
    match px.spec.effective_mode() {
        ir::PixelMode::SlotFeed => {
            px.half = gone(&px.half);
            px.open = gone(&px.open);
            if px.spec.display.is_some() || !kind.is_round() {
                px.led = None;
            }
        }
        ir::PixelMode::CartSeat if px.seated_led.is_some() => {
            px.open = gone(&px.open);
            px.led = None;
        }
        _ => {}
    }
}

/// A PNG's size from its header.
fn png_size(png: &[u8]) -> Option<(i32, i32)> {
    let dim = |at: usize| Some(i32::from_be_bytes(png.get(at..at + 4)?.try_into().ok()?));
    Some((dim(16)?, dim(20)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Any picture comes back pixel for pixel, over whatever the buffer held: flat colour, stripes, a gradient, noise,
    /// rows repeating, runs at the rows' ends and of every short length, one pixel wide.
    #[test]
    fn a_backdrop_gives_back_every_pixel() {
        let mut seed = 0x2545_f491u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        let (w, h) = (37usize, 23usize);
        let mut pictures: Vec<(&str, usize, Vec<u32>)> = vec![
            ("flat", w, vec![0x1b1411; w * h]),
            ("stripes", w, (0..w * h).map(|i| if (i % w) / 3 % 2 == 0 { 0xffffff } else { 0 }).collect()),
            ("gradient", w, (0..w * h).map(|i| (i % w) as u32 * 0x010101).collect()),
            ("rows repeating", w, (0..w * h).map(|i| (i % w * 7 % 5) as u32 + ((i / w) / 4) as u32).collect()),
            ("one wide", 1, (0..h).map(|i| (i / 3) as u32).collect()),
        ];
        pictures.push(("noise", w, (0..w * h).map(|_| noise()).collect()));
        // Runs of every length from 1 to 6, the same in some rows, of chosen colours: every way a run can start and end.
        pictures.push(("short runs", w, (0..w * h).map(|i| ((i % w) * (i % w + 1) / 2 % 7) as u32 * 0x10 + (noise() % 3 == 0) as u32).collect()));
        for (what, w, px) in pictures {
            let b = Backdrop::new(&px, w);
            let mut dst: Vec<u32> = (0..px.len()).map(|_| noise()).collect();
            b.restore(&mut dst);
            assert!(dst == px, "{what}");
        }
        let flat = Backdrop::new(&vec![7u32; 750 * 560], 750);
        assert!(flat.bytes() < 560 * 4 + 64, "a flat page: one run a row ({} bytes)", flat.bytes());
    }

    /// Every system the Mini runs that has a rig: the console and its medium over it fit both panels; a pixel-art rig at
    /// whole screen pixels per art pixel (no uneven pixels). The Game Boys, the GBA, NES, SNES, Mega Drive, Master
    /// System, Game Gear, PC Engine and PlayStation all have one.
    #[test]
    fn every_mini_console_fits_the_screen() {
        for (w, h) in [(640, 480), (750, 560)] {
            for (folder, system, _) in crate::library::SYSTEMS {
                let kind = media::Game::of(system, "x (USA).rom");
                let Some(f) = ir::files(system, kind) else { continue };
                let pixel = is_pixel(&f);
                assert!(pixel || !["gb", "gbc", "gba", "nes", "snes", "megadrive", "mastersystem", "gamegear", "pcengine", "psx"].contains(system), "{system} ({folder:?}): no pixel-art rig");
                let (rig, base) = staged(&f, kind).unwrap();
                let (whole, _) = insert_scene::phone_stage(Some(&rig), base, (w, h));
                let fit = fit_blocks(&rig, base, (w, h));
                let blocks = if pixel { whole_blocks(fit) } else { fit }.min(whole as f32);
                assert!(!pixel || blocks == blocks.round(), "{system} at {w}x{h}: {blocks} screen pixels per art pixel");
                let (half, tall) = extent(&rig, base);
                let k = blocks / ir::SCALE;
                let floor = floor_for(Some(&rig), base, blocks, h, k);
                assert!(2.0 * half * blocks <= w as f32, "{system} at {w}x{h}: too wide");
                // The medium's top over the console: at least on the screen.
                let top = floor as f32 - 10.0 * k - tall * blocks;
                assert!(top >= 0.0, "{system} at {w}x{h}: reaches {top} above the screen");
                assert!(floor <= h, "{system} at {w}x{h}");
            }
        }
    }

    /// A start as the card makes it (`Insert::new`) on a `w` x `h` panel, for a game of `system` named `rom`.
    fn start_of(system: &str, rom: &str, (w, h): (i32, i32)) -> Insert {
        let d = std::env::temp_dir().join(format!("mini-insert-{system}-{w}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let path = d.join("Roms").join(system).join(rom);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
        let mut text = Text::retro_only();
        let mut art = Art::new(None);
        let item = Item { system: system.into(), title: "Game".into(), path, cover: None, spine: None, sealed: false, stickers: Default::default(), patina: Default::default() };
        let front = art.front(&mut text, &item, 1.0);
        let backdrop = Backdrop::new(&vec![0x1b1411u32; (w * h) as usize], w as usize);
        let ins = Insert::new(&mut text, &mut art, &item, front.clone(), None, (40, 70, front.w, front.h), backdrop, (w, h), None);
        std::fs::remove_dir_all(&d).unwrap();
        ins
    }

    /// The consoles with a v0.11.0 pixel-art rig start in it on both panels: its frames, at whole screen pixels per art
    /// pixel, every art pixel a solid square of its own colour (no smoothing, no half pixels at an edge), and the
    /// console and its medium inside the screen. The systems without one keep their rig (the cartridge goes into its
    /// slot, never over the console's face).
    #[test]
    fn a_start_draws_the_v011_pixel_art_console_sharp_on_both_panels() {
        for size in [(640, 480), (750, 560)] {
            for (system, rom) in [("gb", "a.gb"), ("gbc", "a.gbc"), ("gba", "a.gba"), ("nes", "a.nes"), ("snes", "a (Japan).sfc"), ("megadrive", "a.md"), ("mastersystem", "a.sms"), ("gamegear", "a.gg"), ("pcengine", "a.pce"), ("psx", "a.cue")] {
                let ins = start_of(system, rom, size);
                let rig = ins.scene.rig.as_ref().unwrap_or_else(|| panic!("{system} {size:?}: a rig"));
                assert!(rig.pixel.is_some(), "{system} {size:?}: the pixel-art rig, not the photo");
                let s = rig.scale;
                assert!(s >= 1.0 && s == s.round(), "{system} {size:?}: {s} screen pixels per art pixel");
                let kind = media::Game::of(system, rom);
                let closed = system_art::decode(&ir::files(system, kind).unwrap().pixel_frames.unwrap().closed).unwrap();
                let n = s as i32;
                assert_eq!((rig.base.w, rig.base.h), (closed.w as i32 * n, closed.h as i32 * n), "{system} {size:?}");
                for y in 0..rig.base.h {
                    for x in 0..rig.base.w {
                        let art = closed.px[((y / n) as u32 * closed.w + (x / n) as u32) as usize];
                        let got = rig.base.px[(y * rig.base.w + x) as usize];
                        assert!(got == art || (got >> 24 == 0 && art >> 24 == 0), "{system} {size:?}: screen pixel {x},{y} is {got:08x}, its art pixel {art:08x}");
                    }
                }
                let (bw, bh) = (rig.base.w, rig.base.h);
                assert!(bw <= size.0 && bh <= ins.stage.floor, "{system} {size:?}: {bw}x{bh} over the floor {}", ins.stage.floor);
            }
            for (system, rom) in [("ngp", "a.ngc"), ("wonderswan", "a.ws")] {
                let ins = start_of(system, rom, size);
                assert!(ins.scene.rig.is_some(), "{system} {size:?}: its own rig, its slot");
            }
        }
    }

    /// The frames a start never loads (`insert_scene::set_start_only`) or lets go (`slim`) are never drawn: every frame of a slot feed's and a cartridge seat's start is
    /// the same pixel for pixel as with all of them kept, and the rig holds less.
    #[test]
    fn a_slim_start_paints_every_frame_as_with_all_its_frames() {
        for (system, rom) in [("gba", "a.gba"), ("gb", "a.gb"), ("pcengine", "a.pce"), ("snes", "a (Japan).sfc"), ("megadrive", "a.md")] {
            let size = (640, 480);
            // As the mini runs (`enable`): the start's frames only, loaded and kept.
            insert_scene::set_start_only(true);
            let mut slim = start_of(system, rom, size);
            insert_scene::set_start_only(false);
            let mut full = start_of(system, rom, size);
            let (scale, kind) = (slim.scene.rig.as_ref().unwrap().scale, slim.scene.kind);
            let whole = insert_scene::Rigged::load_scaled(system, kind, scale).unwrap();
            let kept = |r: &insert_scene::Rigged| r.pixel.as_ref().map_or(0, |p| p.half.px.len() + p.open.px.len() + p.led.as_ref().map_or(0, |l| l.px.len()));
            assert!(kept(slim.scene.rig.as_ref().unwrap()) < kept(&whole), "{system}: frames let go");
            full.scene.rig = Some(Rc::new(whole));
            let (w, h) = (size.0 as u32, size.1 as u32);
            let end = slim.duration().as_millis() as u64;
            for ms in (0..end).step_by(40) {
                let mut a = vec![0u32; (w * h) as usize];
                let mut b = vec![0u32; (w * h) as usize];
                slim.paint(&mut pocket_ui::gfx::Canvas::new(&mut a, w, h), Duration::from_millis(ms));
                full.paint(&mut pocket_ui::gfx::Canvas::new(&mut b, w, h), Duration::from_millis(ms));
                assert!(a == b, "{system} at {ms} ms: the slim start differs");
            }
        }
    }

    #[test]
    fn tear_halves_are_dropped_after_tear_while_scene_time_stays_offset() {
        let d = std::env::temp_dir().join(format!("mini-insert-tear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rom = d.join("Roms/GBA/Advance Wars.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let mut text = Text::retro_only();
        let mut art = Art::new(None);
        let item = Item {
            system: "gba".into(),
            title: "Advance Wars".into(),
            path: rom,
            cover: None,
            spine: None,
            sealed: false,
            stickers: Default::default(),
            patina: Default::default(),
        };
        let front = art.front(&mut text, &item, 1.0);
        let backdrop = Backdrop::new(&vec![0x1b1411u32; 750 * 560], 750);
        let halves = (Pic::new(front.w, front.h, 0x40ffffff), Pic::new(front.w, front.h, 0x40ffffff));
        let mut ins = Insert::new(&mut text, &mut art, &item, front.clone(), None, (40, 70, front.w, front.h), backdrop, (750, 560), Some(halves));
        assert!(ins.tear.is_some());
        let mut buf = vec![0u32; 750 * 560];
        let before = Duration::from_millis(200);
        ins.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, 750, 560), before);
        assert!(ins.tear.is_some(), "tear halves kept while tearing");
        let after = pocket_ui::shrink_wrap::TEAR + Duration::from_millis(50);
        ins.paint(&mut pocket_ui::gfx::Canvas::new(&mut buf, 750, 560), after);
        assert!(ins.tear.is_none(), "tear halves dropped once TEAR has passed");
        assert_eq!(ins.scene_time(after), (after - pocket_ui::shrink_wrap::LEAD).mul_f32(ins.speed), "scene_time stays offset by LEAD");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn restore_dimmed_and_restore_faded_match_full_pass_pixel_for_pixel() {
        let (w, h) = (64usize, 32usize);
        let mut px = vec![0x1b1411u32; w * h];
        for y in 4..20 {
            for x in 10..42 {
                px[y * w + x] = ((x as u32 * 7) << 16) | ((y as u32 * 11) << 8) | ((x + y) as u32 * 5 & 0xff);
            }
        }
        let b = Backdrop::new(&px, w);
        for keep in [0u32, 64, 128, 200, 256] {
            let mut fast = vec![0xdead_beef; w * h];
            let mut ref_buf = vec![0xdead_beef; w * h];
            b.restore_dimmed(&mut fast, keep);
            b.restore(&mut ref_buf);
            if keep < 256 {
                pocket_ui::gfx::shade_u32_run(&mut ref_buf, keep);
            }
            assert_eq!(fast, ref_buf, "restore_dimmed mismatch at keep={keep}");
        }
        for dark in [0u32, 40, 128, 210, 255] {
            let mut fast = vec![0xdead_beef; w * h];
            let mut ref_buf = vec![0xdead_beef; w * h];
            b.restore_faded(&mut fast, dark);
            b.restore(&mut ref_buf);
            if dark > 0 {
                pocket_ui::gfx::mix_run(&mut ref_buf, 0, dark);
            }
            assert_eq!(fast, ref_buf, "restore_faded mismatch at dark={dark}");
        }
    }

    #[test]
    fn snappy_insert_finishes_within_target_duration_for_gba_snes_gb_gbc() {
        let d = std::env::temp_dir().join(format!("mini-insert-dur-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut text = Text::retro_only();
        let mut art = Art::new(None);
        for (system, ext) in [("gba", "gba"), ("snes", "sfc"), ("gb", "gb"), ("gbc", "gbc")] {
            let rom = d.join(format!("Roms/{}/{}.{ext}", system.to_uppercase(), system));
            std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
            std::fs::write(&rom, b"x").unwrap();
            let item = Item {
                system: system.into(),
                title: "Test Game".into(),
                path: rom,
                cover: None,
                spine: None,
                sealed: false,
                stickers: Default::default(),
                patina: Default::default(),
            };
            let front = art.front(&mut text, &item, 1.0);
            let backdrop = Backdrop::new(&vec![0x1b1411u32; 750 * 560], 750);
            let ins = Insert::new(&mut text, &mut art, &item, front.clone(), None, (40, 70, front.w, front.h), backdrop, (750, 560), None);
            let end_ms = (0..2500u64).step_by(10).find(|&ms| ins.done(Duration::from_millis(ms))).expect("insert must finish");
            assert!(
                (850..=1080).contains(&end_ms),
                "{system}: insert finished in {end_ms} ms (expected 850..=1080 ms)"
            );
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn insert_animation_is_time_based_at_60_fps_and_30_fps_with_same_duration() {
        let d = std::env::temp_dir().join(format!("mini-insert-60fps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let rom = d.join("Roms/GBA/Golden Sun.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        let item = Item {
            system: "gba".into(),
            title: "Golden Sun".into(),
            path: rom,
            cover: None,
            spine: None,
            sealed: false,
            stickers: Default::default(),
            patina: Default::default(),
        };
        let mut text = Text::retro_only();
        let mut art = Art::new(None);
        let front = art.front(&mut text, &item, 1.0);
        let card = vec![0x1b1411u32; 750 * 560];
        let mut ins_60 = Insert::new(&mut text, &mut art, &item, front.clone(), None, (40, 70, front.w, front.h), Backdrop::new(&card, 750), (750, 560), None);
        let mut ins_30 = Insert::new(&mut text, &mut art, &item, front.clone(), None, (40, 70, front.w, front.h), Backdrop::new(&card, 750), (750, 560), None);

        assert_eq!(ins_60.duration(), ins_30.duration(), "wall-clock duration is independent of frame rate");
        let dur_ms = ins_60.duration().as_millis() as u64;
        assert!(dur_ms >= 850 && dur_ms <= 1100, "unexpected duration {dur_ms} ms");

        // Stepping at 16 ms (60 FPS) renders roughly twice as many smooth frames as 33 ms (30 FPS) in the same duration.
        let mut buf60 = vec![0u32; 750 * 560];
        let mut buf30 = vec![0u32; 750 * 560];
        let mut frames_60 = 0u32;
        let mut t = 0u64;
        while !ins_60.done(Duration::from_millis(t)) {
            ins_60.paint_frame(&mut pocket_ui::gfx::Canvas::new(&mut buf60, 750, 560), Duration::from_millis(t), frames_60 > 0);
            frames_60 += 1;
            t += 16;
        }
        let mut frames_30 = 0u32;
        t = 0;
        while !ins_30.done(Duration::from_millis(t)) {
            ins_30.paint_frame(&mut pocket_ui::gfx::Canvas::new(&mut buf30, 750, 560), Duration::from_millis(t), frames_30 > 0);
            frames_30 += 1;
            t += 33;
        }
        assert!(frames_60 > frames_30 + 15, "60 FPS ({frames_60}) must yield substantially more intermediate frames than 30 FPS ({frames_30})");
        assert!(ins_60.progress(Duration::ZERO) == 0.0);
        assert!(ins_60.progress(ins_60.duration() / 2) > 0.45 && ins_60.progress(ins_60.duration() / 2) < 0.55);
        assert!(ins_60.progress(ins_60.duration()) == 1.0);

        // Same wall-clock timestamp paints pixel-identically whether reached at 60 FPS or directly on a slower device.
        let sample_t = Duration::from_millis(dur_ms / 2);
        let mut a = vec![0u32; 750 * 560];
        let mut b = vec![0u32; 750 * 560];
        ins_60.paint(&mut pocket_ui::gfx::Canvas::new(&mut a, 750, 560), sample_t);
        ins_30.paint(&mut pocket_ui::gfx::Canvas::new(&mut b, 750, 560), sample_t);
        assert!(a == b, "time-based interpolation produces identical pixels at the same elapsed timestamp");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
