//! The pictures a Cabinet frame lacks, made by several threads inside that frame: the first shelf needs its walls,
//! boards, some twenty spines and a console at once, all of it arithmetic on pixels (about 450 ms on one core of the
//! RG35XX Plus).
//!
//! The painter works out what is missing (`App::plan_shelves`), hands it over as [`Job`]s and gets each one's picture
//! back ([`all`]). The helpers live only inside that call: nothing they make can be out of date, and none is left when a
//! game starts. A job holds everything its picture depends on; [`make`] asks for no file, no setting and no clock, and it
//! is the only way these pictures are made, with helpers or without.
//!
//! What a painter reads beside its arguments is kept per thread (the palette's blend, the text size, the style, ...). A
//! helper starts with the UI thread's values: [`PaintEnv`].

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use crate::cabinet_art::{self as art, Look, Pic, ShadowMask, ShapeShadow};
use crate::case_patina::{self, PatinaTier};
use crate::case_stickers::{self, CaseStickers};
use crate::font_style::{self, FontStyle, RetroLetters};
use crate::i18n::Lang;
use crate::media::system_spine::{self, Logo};
use crate::media::{self, DiscKind, Game, Medium};
use crate::room_light::Light;
use crate::shrink_wrap;
use crate::system_art::Sprite;
use crate::text::Text;

/// One picture to make.
pub enum Job<'a> {
    /// A shelf's back wall with its board, `inner` high inside, in the room's light.
    Wall { w: i32, inner: i32, seed: u32, light: Light },
    /// The cabinet's top board or its plinth.
    Board { w: i32, h: i32, light: Light },
    Spine(SpineJob),
    /// A system's case with its console's logo where the title goes; the job's title when the logo shows nothing.
    LogoSpine(SpineJob, &'a Logo),
    /// The console beside the TV, as large as fits in `w` x `h`, and its shadow; `glow`: the light a dark one catches
    /// from above on the dark page.
    Console { sprite: &'static Sprite, w: i32, h: i32, glow: Option<u32>, shadow: Shadow },
    /// The shadow of the handheld standing in the TV's place.
    HandShadow { body: &'a Pic, shadow: Shadow },
}

/// Where a shadow falls: right and down, and how soft it is (`ShapeShadow::of`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shadow {
    pub dx: i32,
    pub dy: i32,
    pub blur: i32,
}

/// A case standing on the shelf, everything about it decided.
#[derive(Clone, Debug)]
pub struct SpineJob {
    pub medium: Medium,
    pub look: Look,
    /// As printed (`media::printed_title`).
    pub title: String,
    pub dress: Dress,
    /// A frozen game: what is in its case shows over the top (`media::game_in`).
    pub ajar: Option<(Game, DiscKind)>,
}

/// What lies on a case's own print, from below: wear, stickers, film.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dress {
    pub patina: PatinaTier,
    /// Of the file's name as text.
    pub patina_seed: u64,
    pub case: CaseStickers,
    pub sealed: bool,
    /// Of the file's name as bytes: the stickers' tilt and the film's glare. All 64 bits count in both.
    pub case_seed: u64,
}

/// The title on a shelf's spine is as large as its label takes, 37 px at most: readable at arm's length on the Mini V2,
/// where "Legend of…" at 21 px was not.
pub const SPINE_TITLE: f32 = 37.0;

/// A job's result.
pub enum Made {
    Pic(Pic),
    Console(Pic, ShadowMask),
    Shadow(ShadowMask),
}

/// `spine` (`k` times its shelf size) with what lies on it.
pub fn dressed(text: &mut Text, mut spine: Pic, m: Medium, k: f32, dress: &Dress) -> Pic {
    let Dress { patina, patina_seed, case, sealed, case_seed } = *dress;
    case_patina::apply_spine(&mut spine, patina, patina_seed);
    if !case.is_empty() {
        // The game's first sticker, small at its top above the title.
        let (_, label_y, _, _) = media::spine_label_rect(m, k);
        let w = spine.w;
        case_stickers::on_spine(text, &mut spine, &case, (0, 0, w, label_y), case_seed);
    }
    if sealed {
        shrink_wrap::wrap(&mut spine, media::shelf_scale() * k, case_seed, shrink_wrap::Glare::Spine);
    }
    spine
}

/// A shelf's back wall with its board (`cabinet_art::compartment`) in the room's light.
pub fn wall(w: i32, inner: i32, seed: u32, light: Light) -> Pic {
    let mut pic = art::compartment(w, inner, seed);
    light.tint_all(&mut pic.px);
    pic
}

fn board(w: i32, h: i32, light: Light) -> Pic {
    let mut pic = art::top_board(w, h);
    light.tint_all(&mut pic.px);
    pic
}

/// The spine of a case standing on the shelf.
pub fn spine(text: &mut Text, job: &SpineJob) -> Pic {
    let spine = media::spine_with(text, job.medium, 1.0, job.look, &job.title, SPINE_TITLE);
    finished(text, spine, job)
}

/// The spine of a system's case, `k` times its shelf size, with its console's `logo` on the label instead of a title: the
/// band, the cap and the case's frame stay as they are. The ink goes by the label as it is printed, whatever colour
/// the case asked for (some systems' cases have paper of their own). None for a logo with nothing to see.
pub fn logo_spine(text: &mut Text, m: Medium, k: f32, look: Look, logo: &Logo) -> Option<Pic> {
    let mut spine = media::spine_with(text, m, k, Look { tape: false, ..look }, "", SPINE_TITLE);
    let (x, y, w, h) = media::spine_label_rect(m, k);
    let (w, h) = (w.min(spine.w - x), h.min(spine.h - y));
    let print = system_spine::render(logo, w, h, paper_of(&spine, (x, y, w, h))?)?;
    spine.changed();
    for (i, &p) in print.px.iter().enumerate().filter(|(_, p)| *p >> 24 != 0) {
        spine.blend(x + i as i32 % w, y + i as i32 / w, p & 0xff_ffff, p >> 24);
    }
    Some(spine)
}

/// The mean colour of a part of a picture; None for an empty one.
fn paper_of(p: &Pic, (x, y, w, h): (i32, i32, i32, i32)) -> Option<u32> {
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for row in y..y + h {
        for c in &p.px[(row * p.w + x) as usize..][..w.max(0) as usize] {
            for (s, shift) in sum.iter_mut().zip([16, 8, 0]) {
                *s += (c >> shift & 0xff) as u64;
            }
            n += 1;
        }
    }
    (n > 0).then(|| sum.iter().fold(0, |c, s| c << 8 | (s / n) as u32))
}

/// Everything over a spine's own print: [`dressed`], and the game showing over the top of a frozen one's case.
pub fn finished(text: &mut Text, spine: Pic, job: &SpineJob) -> Pic {
    let spine = dressed(text, spine, job.medium, 1.0, &job.dress);
    match job.ajar {
        Some(game) => media::ajar_spine(text, spine, game, media::shelf_scale(), job.look),
        None => spine,
    }
}

/// Makes one picture.
pub fn make(text: &mut Text, job: &Job) -> Made {
    match job {
        Job::Wall { w, inner, seed, light } => Made::Pic(wall(*w, *inner, *seed, *light)),
        Job::Board { w, h, light } => Made::Pic(board(*w, *h, *light)),
        Job::Spine(job) => Made::Pic(spine(text, job)),
        Job::LogoSpine(job, logo) => Made::Pic(match logo_spine(text, job.medium, 1.0, job.look, logo) {
            Some(print) => finished(text, print, job),
            None => spine(text, job),
        }),
        Job::Console { sprite, w, h, glow, shadow } => {
            let s = sprite.fitted(*w, *h);
            let mut pic = Pic::of(s.w as i32, s.h as i32, s.px);
            if let Some(light) = glow {
                art::light_from_above(&mut pic, *light);
            }
            let mask = ShapeShadow::mask_of(&pic, shadow.dx, shadow.dy, shadow.blur);
            Made::Console(pic, mask)
        }
        Job::HandShadow { body, shadow } => Made::Shadow(ShapeShadow::mask_of(body, shadow.dx, shadow.dy, shadow.blur)),
    }
}

/// What the painters read from the thread they run on. Every `thread_local!` that can change a pixel of a [`Job`] is
/// here, as the value in force on the UI thread wherever it comes from (its own or the program's).
///
/// Not here because they change none: the caches (`media::MADE`, `shrink_wrap::FILMS`, `palette::CACHED_SCHEME`), what
/// belongs to the UI's canvas (`gfx`), and the recorders ([`helpers`] is 0 while one runs). The regions' look
/// (`region_pairs`) is read when the job is made (`media::game_in`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaintEnv {
    style: FontStyle,
    letters: RetroLetters,
    lang: Lang,
    tv: bool,
    type_scale: crate::type_scale::Env,
    step: u32,
    grid: u32,
    shelf_scale: f32,
    blend: u8,
}

impl PaintEnv {
    /// This thread's.
    pub fn here() -> PaintEnv {
        PaintEnv {
            style: font_style::get(),
            letters: font_style::retro_letters(),
            lang: crate::i18n::current(),
            tv: crate::tv_mode::on(),
            type_scale: crate::type_scale::env(),
            step: crate::scaled_layout::step(),
            grid: crate::scaled_layout::grid(),
            shelf_scale: media::shelf_scale(),
            blend: crate::palette::pal().t,
        }
    }

    /// Runs `paint` with these values on this thread and puts its own back. The palette is mixed last: its colours come
    /// from the style.
    pub fn with<R>(self, paint: impl FnOnce() -> R) -> R {
        let PaintEnv { style, letters, lang, tv, type_scale, step, grid, shelf_scale, blend } = self;
        let _style = font_style::for_this_thread(style, letters);
        let _lang = crate::i18n::pin_for_helper(lang);
        let _tv = crate::tv_mode::for_this_thread(tv);
        crate::type_scale::with_env(type_scale, || {
            crate::scaled_layout::with_step_and_grid(step, grid, || {
                media::with_shelf_scale(shelf_scale, || crate::palette::scoped(blend, paint))
            })
        })
    }
}

/// What a helper thread starts with, made on the UI thread.
pub struct Helper {
    env: PaintEnv,
    text: Text,
}

impl Helper {
    /// For a thread that paints as this one does now.
    pub fn of(text: &mut Text) -> Helper {
        Helper { text: text.helper(), env: PaintEnv::here() }
    }

    /// `work` on the thread this is called on.
    pub fn work<R>(mut self, work: impl FnOnce(&mut Text) -> R) -> R {
        let text = &mut self.text;
        self.env.with(|| work(text))
    }
}

/// How much work a job is, roughly in quarters of a millisecond on the H700.
fn points(job: &Job) -> u32 {
    match job {
        Job::Wall { .. } | Job::Console { .. } => 30,
        // The logo is made smaller from its whole file.
        Job::LogoSpine(..) => 12,
        Job::HandShadow { .. } => 9,
        Job::Board { .. } => 5,
        Job::Spine(_) => 4,
    }
}

/// Less than this is done sooner than threads are started: a move along the shelf brings one or two spines.
const WORTH_THREADS: u32 = 24;

/// How many threads help the UI thread with `jobs`: 0 for little work, on one core, and while a check records what is
/// painted in its order; else a thread per other core, three at most, two on a small device (1 GB: each needs about a
/// megabyte). `POCKETUI_SHELF_HELPERS` (0 to 3) says otherwise, for measuring.
pub fn helpers(jobs: &[Job]) -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    if jobs.len() < 2 || jobs.iter().map(points).sum::<u32>() < WORTH_THREADS {
        return 0;
    }
    if crate::text::boxes::on() || crate::scene_check::recording() || crate::i18n::recording() || std::env::var_os(media::SPINE_LINES_ENV).is_some() {
        return 0;
    }
    *MOST.get_or_init(|| {
        if let Some(n) = std::env::var("POCKETUI_SHELF_HELPERS").ok().and_then(|v| v.parse::<usize>().ok()) {
            return n.min(3);
        }
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        (cores - 1).min(if crate::device::small_memory() { 2 } else { 3 })
    })
}

/// The jobs in the order they are taken: what takes long first, and the home-made labels last, so that no two threads
/// wait for their font together while other work is left.
fn order(jobs: &[Job]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by_key(|&i| match &jobs[i] {
        Job::Wall { .. } => 0,
        Job::Console { .. } | Job::HandShadow { .. } => 1,
        Job::Board { .. } | Job::LogoSpine(..) => 2,
        Job::Spine(s) => 3 + u32::from(s.look.tape),
    });
    order
}

/// What [`all`] did, for the log and the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shared {
    /// The threads that helped, and how many of the pictures they made.
    pub helpers: usize,
    pub by_helpers: usize,
}

/// Makes every job's picture, on this thread and `helpers` more; in the jobs' order. All of them are over when it
/// returns. Fewer threads than asked for (none to be had) only take longer.
pub fn all(text: &mut Text, jobs: &[Job], helpers: usize) -> (Vec<Made>, Shared) {
    let order = order(jobs);
    let next = AtomicUsize::new(0);
    let made: Vec<OnceLock<Made>> = jobs.iter().map(|_| OnceLock::new()).collect();
    let run = |text: &mut Text, helper: bool| {
        let mut n = 0;
        while let Some(&i) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
            let _ = made[i].set(make(text, &jobs[i]));
            n += 1;
            if helper {
                // Its masks are kept per thread and up to 16 MiB: three helpers would keep three times that.
                shrink_wrap::forget_films();
            }
        }
        n
    };
    let shared = std::thread::scope(|scope| {
        let mut threads = Vec::new();
        for _ in 0..helpers.min(jobs.len().saturating_sub(1)) {
            let (helper, run) = (Helper::of(text), &run);
            let thread = std::thread::Builder::new().name("shelf-bake".into()).stack_size(1 << 20);
            match thread.spawn_scoped(scope, move || helper.work(|text| run(text, true))) {
                Ok(t) => threads.push(t),
                Err(_) => break,
            }
        }
        run(text, false);
        let helpers = threads.len();
        let by_helpers = threads.into_iter().map(|t| t.join().unwrap_or_else(|e| std::panic::resume_unwind(e))).sum();
        Shared { helpers, by_helpers }
    });
    // Each index was taken once, by a thread that is over: none is empty.
    (made.into_iter().map(|m| m.into_inner().expect("a job without a picture")).collect(), shared)
}
