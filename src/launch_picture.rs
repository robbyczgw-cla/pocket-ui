//! The picture between A and the game's first frame: where the game was left, as the switcher shows it, so starting
//! a game looks like a console waking from standby instead of a black moment. pocket-ui fades the shelf out and this
//! picture in where the game is going to draw it; pocket-core's first frame is then the same picture, and it fades its
//! frame (the screen border) in around it (`overlay::Overlay::draw_veil`).
//! A start with old-TV switch-on omits this preview so the picture first appears after the dark and the line;
//! the intentional picture behind a "Where was I?" reminder is kept (`App::launch_prepared`).
//!
//! Only a picture of the moment the game continues from is shown: the preview of the auto-resume state (pocket-core's
//! `<game>.pstate.auto.png`, RetroArch's `<game>.state.auto.png`), else the frame pocket-ui kept when the game was
//! quit (`lastframe`, the standalone emulators, which resume from their own state written at that Quit). A manual
//! save's preview or the box art would show something else than what comes next, so a game with neither starts as
//! before, from the fading shelf. And only when it does continue ([`Start::shows_picture`]): a game that starts anew
//! (no save states, as PC-98 and ports, or a moment this start leaves out) would flash its last session's picture.
//!
//! Reading and scaling happen on a thread (`prepare`), after the game's process has been started; painting is a copy
//! with one mix per pixel while the launch fade runs, and nothing at all once the game covers pocket-ui.

use std::path::{Path, PathBuf};

use crate::gfx::{mix, Canvas};
use crate::image::{self, Image};
use crate::video::{self, Rect, Scaling};

/// What a start is, as far as its picture goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Start {
    /// The game has a moment this start can go back to (`frozen::is_frozen`).
    pub resumable: bool,
    /// The moment is left out on purpose and the game starts anew (`frozen::AtLaunch::Fresh`).
    pub fresh: bool,
    /// The old TV (or a handheld's display) switches on over the game's first picture (`crt_on`).
    pub tv_on: bool,
    /// A "Where was I?" card waits on the picture (`App::where_was_i_hold`).
    pub reminder: bool,
    /// The Cabinet's playing TV grows into the game (`app_cabinet_tv::Grow`), which is the picture.
    pub grows: bool,
}

impl Start {
    /// The game goes back to its saved moment.
    pub fn continues(&self) -> bool {
        self.resumable && !self.fresh
    }

    /// Whether the picture of where the game was left comes up while it starts. Never when the game doesn't go back
    /// there. Before a TV switching on it would flash over the shelf, unless the card needs it to stand on.
    pub fn shows_picture(&self) -> bool {
        self.continues() && !self.grows && (!self.tv_on || self.reminder)
    }
}

/// What a picture is, which says where it goes on the screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// A raw core frame (auto-resume preview): placed the way pocket-core places the game.
    Resume(PathBuf),
    /// Cut from the screen at Quit: already the shape it was shown in, fitted to the screen.
    Kept(PathBuf),
}

/// The picture for a game whose states start with `base` (`slots::base`), with `kept` the frame `lastframe` keeps.
pub fn source_at(base: &Path, kept: &Path) -> Option<Source> {
    let with = |suffix: &str| {
        let mut p = base.as_os_str().to_owned();
        p.push(suffix);
        PathBuf::from(p)
    };
    let mut resume = crate::slots::auto_previews(&crate::slots::auto_path(base));
    resume.push(with(".state.auto.png"));
    if let Some(p) = resume.into_iter().find(|p| p.is_file()) {
        return Some(Source::Resume(p));
    }
    kept.is_file().then(|| Source::Kept(kept.to_path_buf()))
}

/// The picture for `rom` of `system`, if it has one.
pub fn source(data_dir: &Path, system: &str, rom: &Path) -> Option<Source> {
    source_for_core(data_dir, system, rom, "")
}

/// [`source`] in the moments of `core` (DSperate's and armGBA's are their own, `slots::base_for_core`), as
/// [`prepare_for_core`] paints it.
pub fn source_for_core(data_dir: &Path, system: &str, rom: &Path, core: &str) -> Option<Source> {
    let system = crate::region_pairs::own_system(system, rom);
    let patches = crate::softpatch::active_patches(data_dir, rom);
    source_at(&crate::slots::base_for_core_patched(system, rom, core, &patches), &crate::lastframe::frame_path(data_dir, system, rom))
}

/// How wide a raw core frame of `w` x `h` appears: the switcher's rule (handhelds square pixels, TV systems 4:3).
pub fn display_aspect(system: &str, w: u32, h: u32) -> f32 {
    crate::switcher::display_aspect(system, w, h)
}

/// Where a picture of `w` x `h` goes on a `view_w` x `view_h` screen. `hosted` with `(scaling, turns)`: the game runs
/// in pocket-core with that Picture setting, and a resume preview lands where the game's first frame will, turned
/// `turns` quarter turns as Screen orientation turns the game (`video::turned_shape`; `w` x `h` are the frame's own).
/// Anything else (RetroArch, the standalone emulators, a kept frame) is fitted to the screen at its shape.
pub fn placement(source: &Source, system: &str, w: u32, h: u32, hosted: Option<(video::Placing, u32)>, view_w: u32, view_h: u32) -> Rect {
    match (source, hosted) {
        (Source::Resume(_), Some((placing, turns))) => {
            let (dw, dh, aspect) = video::turned_shape(w, h, display_aspect(system, w, h), 0, turns);
            placing.rect(view_w, view_h, dw, dh, aspect)
        }
        (Source::Resume(_), None) => video::dest_rect(Scaling::Aspect, view_w, view_h, w, h, display_aspect(system, w, h)),
        (Source::Kept(_), _) => video::dest_rect(Scaling::Aspect, view_w, view_h, w, h, 0.0),
    }
}

/// A picture ready to paint: scaled to its place on the screen.
pub struct Prepared {
    pub rom: PathBuf,
    pub x: i32,
    pub y: i32,
    pub img: Image,
}

impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Prepared({}, {}x{} at {},{})", self.rom.display(), self.img.w, self.img.h, self.x, self.y)
    }
}

/// Reads the picture of `rom` and scales it to its place (nearest neighbour, as pocket-core's default Sharp shows
/// pixels). `hosted`: the game's Picture scaling and Screen orientation's quarter turns when pocket-core plays it. None
/// when the game has no picture.
pub fn prepare(data_dir: &Path, system: &str, rom: &Path, hosted: Option<(video::Placing, u32)>, view_w: u32, view_h: u32) -> Option<Prepared> {
    prepare_for_core(data_dir, system, rom, "", hosted, view_w, view_h)
}

pub fn prepare_for_core(data_dir: &Path, system: &str, rom: &Path, core: &str, hosted: Option<(video::Placing, u32)>, view_w: u32, view_h: u32) -> Option<Prepared> {
    let patches = crate::softpatch::active_patches(data_dir, rom);
    let src = source_at(&crate::slots::base_for_core_patched(system, rom, core, &patches), &crate::lastframe::frame_path(data_dir, system, rom))?;
    let file = match &src {
        Source::Resume(p) | Source::Kept(p) => p,
    };
    let mut img = image::load_png(file)?;
    let r = placement(&src, system, img.w, img.h, hosted, view_w, view_h);
    // A resume preview is the core's frame; the game turned by Screen orientation draws it turned (a kept frame was
    // cut from the screen, turned already).
    let turns = hosted.map_or(0, |(_, t)| t & 3);
    if matches!(src, Source::Resume(_)) && turns != 0 {
        let (w, h, px) = video::turn_pixels(img.w, img.h, &img.px, turns);
        img = Image { w, h, px };
    }
    Some(Prepared { rom: rom.to_path_buf(), x: r.x as i32, y: r.y as i32, img: scaled(&img, r.w, r.h) })
}

/// `img` at `w` x `h`, nearest neighbour.
pub fn scaled(img: &Image, w: u32, h: u32) -> Image {
    let (w, h) = (w.max(1), h.max(1));
    let mut px = Vec::with_capacity((w * h) as usize);
    for ty in 0..h {
        let sy = (ty as u64 * img.h as u64 / h as u64) as u32;
        let row = &img.px[(sy * img.w) as usize..((sy + 1) * img.w) as usize];
        px.extend((0..w).map(|tx| row[(tx as u64 * img.w as u64 / w as u64) as usize]));
    }
    Image { w, h, px }
}

/// Paints the picture over what is on the canvas, `alpha` 0 (not at all) to 255 (as it is).
pub fn paint(c: &mut Canvas, p: &Prepared, alpha: u8) {
    if alpha == 0 {
        return;
    }
    if c.n() == 1 {
        let c_w = c.w;
        let (w, h) = (p.img.w as i32, p.img.h as i32);
        let (x0, x1) = (p.x.max(0), (p.x + w).min(c.w));
        for row in p.y.max(0)..(p.y + h).min(c.h) {
            let src = &p.img.px[((row - p.y) * w) as usize..((row - p.y + 1) * w) as usize];
            let dst = &mut c.pixels_mut()[(row * c_w) as usize..((row + 1) * c_w) as usize];
            for x in x0..x1 {
                let s = src[(x - p.x) as usize];
                dst[x as usize] = if alpha == 255 { s } else { mix(dst[x as usize], s, alpha as u32) };
            }
        }
        return;
    }
    // Painted natively (docs/dev/native-paint.md): the picture's 2:1 mean (`copy_design`, the old picture bit for bit
    // at full alpha); while it fades in, that mixed with the screen pixels it covers (the mean of the mix, within a
    // step of rounding).
    let stride = c.stride();
    let rows = c.pixels().len() / stride.max(1);
    let (x0, y0) = (p.x.max(0), p.y.max(0));
    let (x1, y1) = ((p.x + p.img.w as i32).min(c.w), (p.y + p.img.h as i32).min(c.h));
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (sx0, sy0, _, _) = c.cell(x0, y0);
    let (sx1, sy1, _, _) = c.cell(x1 - 1, y1 - 1);
    let (sx0, sx1) = (sx0.max(0) as usize, ((sx1 + 1).max(0) as usize).min(stride));
    let (sy0, sy1) = (sy0.max(0) as usize, ((sy1 + 1).max(0) as usize).min(rows));
    let saved: Vec<u32> = if alpha == 255 { Vec::new() } else { (sy0..sy1).flat_map(|r| c.pixels()[r * stride + sx0..r * stride + sx1].to_vec()).collect() };
    c.copy_design(p.x, p.y, p.img.w as usize, &p.img.px, None);
    if alpha == 255 {
        return;
    }
    let span = sx1 - sx0;
    for (k, r) in (sy0..sy1).enumerate() {
        let line = &mut c.pixels_mut()[r * stride + sx0..r * stride + sx1];
        for (px, old) in line.iter_mut().zip(&saved[k * span..(k + 1) * span]) {
            *px = mix(*old, *px, alpha as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("launchpic-{name}"))
    }

    /// Every start there is: the picture only where the game goes back to its moment, whatever else is on.
    #[test]
    fn only_a_start_that_goes_back_to_its_moment_shows_the_picture() {
        for bits in 0..32u8 {
            let on = |i: u8| bits & (1 << i) != 0;
            let s = Start { resumable: on(0), fresh: on(1), tv_on: on(2), reminder: on(3), grows: on(4) };
            if !s.resumable || s.fresh {
                assert!(!s.continues() && !s.shows_picture(), "starts anew: {s:?}");
            } else {
                assert!(s.continues(), "{s:?}");
                assert_eq!(s.shows_picture(), !s.grows && (s.reminder || !s.tv_on), "{s:?}");
            }
        }
    }

    #[test]
    fn the_resume_preview_comes_first_then_the_kept_frame_and_nothing_else() {
        let d = dir("source");
        let base = d.join("uCity");
        let kept = d.join("frames/gbc/uCity.png");
        assert_eq!(source_at(&base, &kept), None, "nothing yet");
        // A manual save's preview is not what the game continues from.
        std::fs::write(d.join("uCity.pstate.1.png"), b"x").unwrap();
        assert_eq!(source_at(&base, &kept), None);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, b"x").unwrap();
        assert_eq!(source_at(&base, &kept), Some(Source::Kept(kept.clone())));
        std::fs::write(d.join("uCity.state.auto.png"), b"x").unwrap();
        assert_eq!(source_at(&base, &kept), Some(Source::Resume(d.join("uCity.state.auto.png"))), "RetroArch's");
        std::fs::write(d.join("uCity.pstate.auto.png"), b"x").unwrap();
        assert_eq!(source_at(&base, &kept), Some(Source::Resume(d.join("uCity.pstate.auto.png"))), "pocket-core's first");
    }

    #[test]
    fn a_resume_preview_lands_where_pocket_core_draws_the_game() {
        let src = Source::Resume(PathBuf::from("x.png"));
        // Game Boy Color, Native: the largest whole multiple of 144 lines, 7x, centred.
        let r = placement(&src, "gbc", 160, 144, Some((Scaling::Native.into(), 0)), 1240, 1080);
        assert_eq!(r, video::dest_rect(Scaling::Native, 1240, 1080, 160, 144, 160.0 / 144.0));
        assert_eq!((r.w, r.h), (1120, 1008));
        // SNES at 4:3 whatever its 256x224 frame says, like the switcher.
        let r = placement(&src, "snes", 256, 224, Some((Scaling::Aspect.into(), 0)), 1240, 1080);
        assert_eq!((r.w, r.h), (1240, 930));
        // Not pocket-core: fitted to the screen.
        let r = placement(&src, "gbc", 160, 144, None, 1240, 1080);
        assert_eq!(r.h, 1080);
        let kept = Source::Kept(PathBuf::from("k.png"));
        let r = placement(&kept, "ps2", 640, 448, Some((Scaling::Native.into(), 0)), 1240, 1080);
        assert_eq!((r.w, r.h), (1240, 868), "a kept frame keeps its own shape");
        // Screen orientation: turned as pocket-core turns the game, a Game Boy picture 6x of its 144x160 turned shape.
        let r = placement(&src, "gbc", 160, 144, Some((Scaling::Native.into(), 1)), 1240, 1080);
        assert_eq!(r, video::dest_rect(Scaling::Native, 1240, 1080, 144, 160, 144.0 / 160.0));
        assert_eq!((r.w, r.h), (864, 960));
        assert_eq!(placement(&kept, "ps2", 640, 448, Some((Scaling::Native.into(), 1)), 1240, 1080).w, 1240, "a kept frame is turned already");
    }

    #[test]
    fn painting_mixes_in_the_picture_and_stays_on_the_canvas() {
        let img = Image { w: 2, h: 2, px: vec![0xffffff; 4] };
        let p = Prepared { rom: PathBuf::new(), x: 3, y: -1, img: scaled(&img, 4, 3) };
        assert_eq!((p.img.w, p.img.h), (4, 3));
        let mut buf = vec![0u32; 5 * 4];
        let mut c = Canvas::new(&mut buf, 5, 4);
        paint(&mut c, &p, 255);
        // Columns 3 and 4, rows 0 and 1 (the picture starts one row above the canvas and runs off its right edge).
        let lit: Vec<usize> = buf.iter().enumerate().filter(|(_, v)| **v == 0xffffff).map(|(i, _)| i).collect();
        assert_eq!(lit, vec![3, 4, 8, 9]);
        let mut buf = vec![0u32; 5 * 4];
        let mut c = Canvas::new(&mut buf, 5, 4);
        paint(&mut c, &p, 128);
        assert_eq!(c.pixels()[3], mix(0, 0xffffff, 128));
        paint(&mut c, &p, 0);
        assert_eq!(c.pixels()[3], mix(0, 0xffffff, 128), "alpha 0 paints nothing");
    }

    #[test]
    fn painted_natively_the_picture_and_its_fade_look_as_before() {
        // A game's picture over a page, at full alpha the old picture bit for bit, fading in within steps of rounding.
        let img = Image { w: 160, h: 144, px: (0..160 * 144).map(|i| (i * 0x01_07_13) & 0xff_ffff).collect() };
        for (x, y, w, h) in [(80, 40, 960, 864), (81, 41, 961, 863), (-30, -10, 1340, 1000)] {
            let p = Prepared { rom: PathBuf::new(), x, y, img: scaled(&img, w, h) };
            for alpha in [255u8, 1, 90, 200] {
                let paint = |c: &mut Canvas| {
                    c.clear(0x1b1712);
                    c.rect(0, 600, 1280, 360, 0xd8cfc0);
                    paint(c, &p, alpha);
                };
                let mut design = vec![0u32; 1280 * 960];
                paint(&mut Canvas::new(&mut design, 1280, 960));
                let mut old = vec![0u32; 640 * 480];
                crate::scaled_layout::ScaledFrame::default().downscale(&design, (1280, 960), &mut old, (640, 480));
                let mut new = vec![0u32; 640 * 480];
                paint(&mut Canvas::screen(&mut new, (640, 480), 2));
                let worst = old.iter().zip(&new).map(|(a, b)| [0, 8, 16].iter().map(|s| ((a >> s) & 0xff).abs_diff((b >> s) & 0xff)).max().unwrap()).max().unwrap();
                if alpha == 255 {
                    assert_eq!(old, new, "at {x},{y} {w}x{h}: the old picture");
                } else {
                    assert!(worst <= 2, "at {x},{y} {w}x{h} alpha {alpha}: {worst} steps apart");
                }
            }
        }
    }
}
