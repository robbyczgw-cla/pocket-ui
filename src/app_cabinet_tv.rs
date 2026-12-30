//! Part of the pocket-ui binary: the CRT TV on the Cabinet's top board (`pocket_ui::cabinet_tv`), showing the selected
//! game's screenshot. It stands at the board's right end, in the showcase; the case out of the shelf keeps clear of
//! it (`paint_out` reads [`TvState::left`]). Its size follows the screen, not the case, so it doesn't change as the
//! selection moves: about a fifth of the screen's height, a whole number of screen pixels a template pixel where it is
//! two or more (on dense 1080-line screens half a step over the next one up, `DENSE_H`), left out where its glass would be under 60 px high or
//! the showcase has no room for it.
//! Its place is the cabinet's (`App::cabinet_plan`), the same on every shelf; a handheld game's handheld stands in it
//! instead (`cabinet_tv::handheld`), the game on its display.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use pocket_ui::cabinet_art::{self as art, Pic};
use pocket_ui::cabinet_tv::{self, Body, Loader, Want};
use pocket_ui::gfx::Canvas;

use pocket_ui::shelf_bake::{self, Job, Made, Shadow};

use super::App;

/// The TV's height as a share of the screen's.
const SHARE: f32 = 0.21;
/// From the cabinet's right inner wall.
const GAP: i32 = 30;
/// The warm light from above on the dark page, caught by a console of dark plastic (`cabinet_art::light_from_above`).
const ROOM_LIGHT: u32 = 0xffe9cc;

#[derive(Default)]
pub(crate) struct TvState {
    loader: Option<Loader>,
    /// Optional UI wake-up passed to `Loader` so background TV decoding stays at 0 fps instead of polling.
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// The active TV or handheld body (always the newest entry of `bodies`), plus a 16-entry LRU cache so switching
    /// between console eras or handhelds reuses them instead of rebuilding the chassis and its half copy on every move.
    body: Option<((i32, usize), Rc<Body>)>,
    bodies: Vec<((i32, usize), bool, Rc<Body>)>,
    /// What the glass shows, the picture before it while the crossfade runs, and when it began.
    shown: Option<(Want, Option<Rc<Pic>>)>,
    /// Files changed at the same paths: ask the worker again, keeping the old picture until its replacement arrives.
    refresh: bool,
    prev: Option<Option<Rc<Pic>>>,
    since: Option<Instant>,
    /// The TV with its screen as painted last (the same picture, at rest, is not made again).
    frame: Option<(usize, usize, u32, Rc<Pic>)>,
    /// The TV's left edge this frame (None: no TV): the case out of the shelf stays left of it.
    pub(crate) left: Option<i32>,
    /// The TV's place this frame (x, y, w, h): the same on every shelf; a handheld stands in it instead of the TV.
    pub(crate) place: Option<(i32, i32, i32, i32)>,
    /// What stands there: true for a handheld.
    pub(crate) handheld: bool,
    /// Where the TV or handheld was painted this frame (x, y, w, h): a handheld wider than the TV reaches into the
    /// console's empty place (`HAND_WIDE`).
    pub(crate) drawn: Option<(i32, i32, i32, i32)>,
    /// Recent evening TV glows (`tv_glow`), newest last: switching between era TVs (wood, black, silver) shifts the
    /// glass center by a few pixels, so keeping the last few avoids rebuilding the glow and its `ShadePlan` on every
    /// era change.
    glows: Vec<pocket_ui::tv_glow::Glow>,
    /// The showcase (prototype, `pocket_ui::showcase`): the game on the glass and since when it is chosen.
    rest: Option<(Want, Instant)>,
    /// Whether the game resting on the glass may play (checked once per game: a few file lookups).
    plays: Option<(Want, bool)>,
    /// The run playing on the glass now.
    live: Option<Live>,
    /// The game whose run ended: it doesn't start again until another game was chosen.
    played: Option<Want>,
    /// Runs told to stop, waited for off the frame.
    reap: Vec<(std::process::Child, Instant)>,
    /// The redraw at the end of the rest was asked for.
    dwell_asked: bool,
    /// Where the TV stood in the last whole frame (its top left), for frames that paint only the TV.
    at: Option<(i32, i32)>,
    /// A run being started off the frame (copying pocket-core into memory, `showcase::command`): the game, its frame
    /// file, and the run once it is there. Runs that come for a game no longer resting are stopped as they arrive.
    starting: Option<(Want, PathBuf, Receiver<Started>)>,
    orphans: Vec<Receiver<Started>>,
    /// A pressed on the playing TV: the picture growing out of it into the game (`showcase_hand_over`).
    pub(crate) grow: Option<Grow>,
    /// The selected game's console beside the TV (`console_beside`): its picture made at a size, lit for the dark page
    /// where it is dark plastic, and its shadow (key: the system's picture, the box it fits, the page's light).
    /// The last few, newest last: going back to a shelf finds its console made.
    console: Vec<(ConsoleKey, Rc<Pic>, Rc<art::ShapeShadow>)>,
    /// The console's place this frame (x, y, w, h): left of the TV, the same on every shelf (a narrower console stands
    /// at its right end, by the TV); None where it has no room (or no TV).
    pub(crate) console_place: Option<(i32, i32, i32, i32)>,
    /// The screen (w, h) `place`, `left` and `console_place` were set for (the seasons' pieces keep clear of them and are
    /// placed again when they were set for another size, `app_seasons::cabinet_season`).
    pub(crate) placed_for: (i32, i32),
    /// Where the console stands this frame (None: a handheld's game, or one without a console picture).
    pub(crate) console_at: Option<(i32, i32, i32, i32)>,
    /// The shadows of the handhelds that stood in the TV's place, in their shapes (key: the body's), the last one last.
    hand_shadow: Vec<((i32, usize), Rc<art::ShapeShadow>)>,
    /// The power light of the handheld in the TV's place: the battery it shows (`frame_led`, read every 10 s).
    hand_light: Option<pocket_ui::frame_led::Clock>,
}

/// A run started off the frame: the process, its core, and what it plays if A may go on from it (`showcase::Origin`).
pub(crate) type Started = Option<(std::process::Child, PathBuf, Option<pocket_ui::showcase::Origin>)>;
use std::sync::mpsc::Receiver;

/// A on the playing TV (`App::showcase_hand_over`): the TV's picture grows to where pocket-core draws the game, which
/// goes on from that very frame.
pub(crate) struct Grow {
    rom: PathBuf,
    /// The state the run handed over, for pocket-core (`showcase::STATE_ENV`), and what the run was.
    pub(crate) state: PathBuf,
    pub(crate) origin: pocket_ui::showcase::Origin,
    /// The glass on the screen at A, and the TV's picture on it then.
    from: (i32, i32, i32, i32),
    tv: Rc<Pic>,
    /// The game's own picture: as the run stopped at it, and scaled to where the game will draw it.
    rx: Option<std::sync::mpsc::Receiver<Option<(pocket_ui::image::Image, pocket_ui::launch_picture::Prepared)>>>,
    game: Option<(pocket_ui::image::Image, pocket_ui::launch_picture::Prepared)>,
    asked: Instant,
    /// When it began to grow (once the game's picture was there, or given up on), and how long it takes.
    began: Option<Instant>,
    long: std::time::Duration,
    /// pocket-core was told the picture has grown (`startup::skip_hold`).
    told: bool,
    /// The shelf as the grow's first frame painted it (its size, its pixels): later frames start from it.
    kept: Option<(i32, i32, Vec<u32>)>,
}

/// A frame was asked for by anything but the TV (`App::request_redraw`): it paints everything.
pub(crate) static FULL_REDRAW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
/// A frame was asked for by the TV's showcase only (`App::request_tv_redraw`).
pub(crate) static TV_REDRAW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A showcase run: the second pocket-core and the screens it writes.
pub(crate) struct Live {
    want: Want,
    child: std::process::Child,
    /// The core the run plays: A goes on from it only when the game starts on the same one.
    core: PathBuf,
    /// What it plays, fixed before it started; None: a game that A starts the usual way.
    origin: Option<pocket_ui::showcase::Origin>,
    reader: pocket_ui::showcase::Reader,
    file: PathBuf,
    started: Instant,
    pic: Option<Rc<Pic>>,
    /// Screens taken from the run.
    pub(crate) frames: u32,
}

impl TvState {
    /// Takes in what [`TvMissing::job`] made.
    pub(crate) fn keep(&mut self, missing: &TvMissing, made: Made) {
        match (missing, made) {
            (TvMissing::Console { key, .. }, Made::Console(pic, shadow)) => {
                if self.console.len() >= CONSOLES_KEPT {
                    self.console.remove(0);
                }
                self.console.push((*key, Rc::new(pic), Rc::new(shadow.into())));
            }
            (TvMissing::HandShadow { key, .. }, Made::Shadow(shadow)) => {
                if self.hand_shadow.len() >= HAND_SHADOWS_KEPT {
                    self.hand_shadow.remove(0);
                }
                self.hand_shadow.push((*key, Rc::new(shadow.into())));
            }
            _ => {}
        }
    }

    /// The console made at `key`, the newest from now on.
    fn console_kept(&mut self, key: ConsoleKey) -> Option<(Rc<Pic>, Rc<art::ShapeShadow>)> {
        let kept = self.console.remove(self.console.iter().position(|(k, ..)| *k == key)?);
        let found = (kept.1.clone(), kept.2.clone());
        self.console.push(kept);
        Some(found)
    }

    /// The handheld's shadow made at `key`, the newest from now on.
    fn hand_shadow_kept(&mut self, key: (i32, usize)) -> Option<Rc<art::ShapeShadow>> {
        let kept = self.hand_shadow.remove(self.hand_shadow.iter().position(|(k, _)| *k == key)?);
        let found = kept.1.clone();
        self.hand_shadow.push(kept);
        Some(found)
    }

    pub(crate) fn pictures_changed(&mut self) {
        if let Some(loader) = &mut self.loader {
            loader.invalidate();
        }
        self.refresh = true;
    }

    /// Drain replies even when a page hides the Cabinet; a completed job must no longer keep frames running.
    pub(crate) fn poll(&mut self) -> bool {
        self.loader.as_mut().is_some_and(Loader::poll)
    }

    fn select(&mut self, want: Want, data_dir: &Path, inline: bool, now: Instant) {
        // A new desk can arrive mid-crossfade or during a live showcase. Stop
        // the showcase before clearing both layers and the fade so
        // `showcase_stop` cannot write the old frame back into `prev`. The next
        // console brings a TV of its own at once: the last console's game never
        // plays on it, not for the moment its own picture takes.
        let changed = |old: &Want| old.console_fallback != want.console_fallback || old.system != want.system || old.lcd != want.lcd;
        let display_changed = self.shown.as_ref().is_some_and(|(old, _)| changed(old))
            || self.live.as_ref().is_some_and(|live| changed(&live.want));
        if display_changed || self.rest.as_ref().is_none_or(|(w, _)| !same_game(w, &want)) {
            self.showcase_stop();
            self.rest = Some((want.clone(), now));
            self.played = None;
            self.dwell_asked = false;
        }
        if display_changed {
            self.shown = None;
            self.prev = None;
            self.since = None;
        }
        let loader = self.loader.get_or_insert_with(|| match self.wake.clone() {
            Some(wake) => Loader::with_wake(data_dir, wake),
            None => Loader::new(data_dir),
        });
        loader.poll();
        if inline && loader.get(&want).is_none() {
            loader.settle(&want);
        }
        if self.refresh || self.shown.as_ref().is_none_or(|(w, _)| *w != want) {
            if let Some(pic) = loader.get(&want) {
                let before = self.shown.take().map(|(_, p)| p);
                let fade = before.is_some() && pocket_ui::motion::allowed(pocket_ui::motion::Kind::Fade) && !inline;
                self.prev = if fade { before } else { None };
                self.since = fade.then_some(now);
                self.shown = Some((want, pic));
                self.refresh = false;
            }
        }
    }

    /// The TV with its screen now: the picture on the glass, crossfading from the one before.
    fn compose(&mut self, body: &Body, now: Instant) -> Rc<Pic> {
        let a = match self.since {
            Some(t) if now.duration_since(t) < cabinet_tv::FADE => {
                let x = now.duration_since(t).as_secs_f32() / cabinet_tv::FADE.as_secs_f32();
                (x * x * (3.0 - 2.0 * x) * 255.0) as u32
            }
            _ => {
                self.since = None;
                self.prev = None;
                255
            }
        };
        let ptr = |p: &Option<Rc<Pic>>| p.as_ref().map_or(0, |p| Rc::as_ptr(p) as usize);
        let live = self.live.as_ref().and_then(|l| l.pic.clone()).or_else(|| self.grow.as_ref().map(|g| g.tv.clone()));
        let cur = live.or_else(|| self.shown.as_ref().map(|(_, p)| p.clone()).unwrap_or(None));
        let prev = self.prev.clone().unwrap_or(None);
        let key = (ptr(&cur), ptr(&prev), a);
        let pic = match &self.frame {
            Some((k1, k2, k3, p)) if (*k1, *k2, *k3) == key => p.clone(),
            _ => {
                // A picture made for another glass (the TV's, as a handheld game's handheld comes) is not shown on this one.
                // The same console's picture made for a glass a little other in size is stretched onto this one until its
                // own is made, so the tube does not go dark between; a picture of another shape stays out.
                let (gw, gh) = (body.glass.2, body.glass.3);
                let onto = |s: &Rc<Pic>| -> Option<Rc<Pic>> {
                    if (s.w, s.h) == (gw, gh) {
                        return Some(s.clone());
                    }
                    let near = body.quad.is_none() && s.w > 0 && s.h > 0 && gw > 0 && gh > 0 && {
                        let r = (s.w as f32 / s.h as f32) / (gw as f32 / gh as f32);
                        (0.8..1.25).contains(&r)
                    };
                    near.then(|| Rc::new(stretched(s, gw, gh)))
                };
                let old = prev.as_ref().and_then(onto);
                let new = cur.as_ref().and_then(onto);
                let p = body.pic.clone_and_patch(body.glass, |p| {
                    if let Some(old) = old.as_ref() {
                        cabinet_tv::show(p, body.glass, &body.mask, old, 255);
                    }
                    if let Some(new) = new.as_ref() {
                        cabinet_tv::show(p, body.glass, &body.mask, new, a);
                    }
                });
                let p = Rc::new(p);
                self.frame = Some((key.0, key.1, key.2, p.clone()));
                p
            }
        };
        pic
    }

    /// Nothing stands on the board for the selection (`paint_cabinet_tv`: a handheld game whose handheld the lower desk
    /// shows): a run on the glass ends, the glass forgets its picture and its rest, so the next game on a TV rests anew
    /// before its showcase and never shows this one's picture.
    pub(crate) fn hide(&mut self) {
        self.showcase_stop();
        self.rest = None;
        self.played = None;
        self.dwell_asked = false;
        self.shown = None;
        self.prev = None;
        self.since = None;
        self.frame = None;
        self.body = None;
        self.handheld = false;
    }

    /// True while Cabinet TV still owns a running, starting, orphaned, or unreaped showcase child.
    /// Pocket TV must wait for this to clear before spawning its own demo so two showcase processes
    /// never overlap during a Cabinet TV -> Pocket TV transition.
    pub(crate) fn has_pending_cleanup(&self) -> bool {
        self.starting.is_some() || self.live.is_some() || !self.orphans.is_empty() || !self.reap.is_empty()
    }

    /// Reaps terminated Cabinet TV showcase children and late-arriving orphaned starters without blocking.
    pub(crate) fn reap_children(&mut self, now: Instant) {
        self.reap(now);
    }

    #[cfg(test)]
    pub(crate) fn install_test_live_child(&mut self, child: std::process::Child, file: PathBuf) {
        let want = Want {
            system: "snes".into(),
            rom: PathBuf::from("/roms/snes/Cabinet.sfc"),
            cover: None,
            w: 160,
            h: 120,
            lcd: false,
            console_fallback: false,
            quad: None,
            played: pocket_ui::look_settings::TvPlayed::Saved,
        };
        self.live = Some(Live {
            want,
            child,
            core: PathBuf::from("/cores/snes9x_libretro.so"),
            origin: None,
            reader: pocket_ui::showcase::Reader::new(&file),
            file,
            started: Instant::now(),
            pic: None,
            frames: 0,
        });
    }

    #[cfg(test)]
    pub(crate) fn install_test_starting_rx(
        &mut self,
        rx: Receiver<Started>,
        file: PathBuf,
    ) {
        let want = Want {
            system: "snes".into(),
            rom: PathBuf::from("/roms/snes/CabinetStarting.sfc"),
            cover: None,
            w: 160,
            h: 120,
            lcd: false,
            console_fallback: false,
            quad: None,
            played: pocket_ui::look_settings::TvPlayed::Saved,
        };
        self.starting = Some((want, file, rx));
    }

    /// A showcase run is playing on the glass.
    pub(crate) fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Screen-space rectangle `(x, y, w, h)` of the Cabinet TV glass from the last frame, if visible.
    pub(crate) fn glass_rect(&self) -> Option<(i32, i32, i32, i32)> {
        let (x, y) = self.at?;
        let (_, body) = self.body.as_ref()?;
        let (gx, gy, gw, gh) = body.glass;
        (gw > 0 && gh > 0).then_some((x + gx, y + gy, gw, gh))
    }

    /// Stops the run on the glass (if any); the still picture comes back with a crossfade.
    pub(crate) fn showcase_stop(&mut self) {
        if let Some((_, file, rx)) = self.starting.take() {
            pocket_ui::showcase::clear(&[&file]);
            self.orphans.push(rx);
        }
        let Some(mut live) = self.live.take() else { return };
        unsafe { libc::kill(live.child.id() as libc::pid_t, libc::SIGTERM) };
        if live.pic.is_some() {
            self.prev = Some(live.pic.take());
            self.since = Some(Instant::now());
        }
        pocket_ui::showcase::clear(&[&live.file]);
        self.reap.push((live.child, Instant::now()));
    }

    /// The run being started is there: it plays from now (its game is still the one resting, `select` stops it
    /// otherwise). None from the thread: it couldn't start, and the TV keeps its still picture.
    fn poll_starting(&mut self, now: Instant) {
        let Some((_, _, rx)) = &self.starting else { return };
        match rx.try_recv() {
            Ok(Some((child, core, origin))) => {
                let (want, file, _) = self.starting.take().unwrap();
                self.live = Some(Live { want, child, core, origin, reader: pocket_ui::showcase::Reader::new(&file), file, started: now, pic: None, frames: 0 });
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.played = self.starting.take().map(|(w, ..)| w);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    /// Waits for stopped runs without blocking; one that doesn't end within 2 s is killed.
    fn reap(&mut self, now: Instant) {
        // A run that came after its game was left: stopped as it arrives.
        let mut late = Vec::new();
        self.orphans.retain(|rx| match rx.try_recv() {
            Ok(Some((child, ..))) => {
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                late.push((child, now));
                false
            }
            Ok(None) | Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
        });
        self.reap.extend(late);
        self.reap.retain_mut(|(child, since)| {
            if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
                return false;
            }
            if now.duration_since(*since) > std::time::Duration::from_secs(2) {
                let _ = child.kill();
                let _ = child.wait();
                return false;
            }
            true
        });
    }

    /// A screen is crossfading (or still being made when no wake callback drives redraws): the frames go on.
    pub(crate) fn busy(&self, now: Instant) -> bool {
        (self.wake.is_none() && self.loader.as_ref().is_some_and(Loader::waiting))
            || self.since.is_some_and(|t| now.duration_since(t) < cabinet_tv::FADE)
    }
}

/// The TV's scale for a screen `w` x `h` with `room` px of showcase above the board: None where it is left out.
pub(crate) fn tv_scale(w: i32, h: i32, room: i32) -> Option<f32> {
    tv_scale_with(w, h, room, true)
}

/// `tv_scale`, `bigger` false: as on screens under `DENSE_H` lines (where the console beside the bigger TV leaves the case too little
/// room, `paint_cabinet_tv` steps back towards it).
pub(crate) fn tv_scale_with(w: i32, h: i32, room: i32, bigger: bool) -> Option<f32> {
    let t = cabinet_tv::template();
    let want = (h as f32 * SHARE * super::app_cabinet::show_grow(room)).min(room as f32 - 12.0);
    let f = want / t.body.h as f32;
    // Whole template pixels from 2 up. A screen laid out at twice its size (640 x 480) rounds up: its TV stood a third
    // smaller than the case beside it, the game on its glass hard to make out; one step more is the case's height, and
    // 1.5 screen pixels a template pixel look even after the halving (step 2 showcase, the H700). So does every 4:3
    // screen laid out larger than it is: 960 x 720 has the same 1280 x 960 page (step 1, four of its pixels on three of
    // the screen's) and stood with the TV of a native 1280 x 960 screen, 0.148 of the height.
    // A 4:3 screen under 900 lines painted natively (the Brick's 1024x768, step 1) rounds up to the next half step: its
    // TV is 0.231 of the height, the Plus's 0.222, and the console beside it (`CONSOLE_H` of it) as large (photos of the
    // Brick, 0.6: rounded down to whole steps the TV was 0.185 and the console 60 lines, with empty room over both).
    // A dense screen of 1080 lines and more painted natively (the RG556's and the Pocket 5's 1920x1080 on 5.5", the Mini
    // V2's 1240x1080 on 3.9"): rounded down, its TV was ~210 lines, a centimetre of glass (30.11.2026 on the
    // RG556): it goes half a template pixel over the next whole one (`DENSE_H`), up to `DENSE_WIDE` of the width.
    // Other natively painted screens (the Smart Pro's 1280x720, 1280x800) still round down.
    let step = pocket_ui::scaled_layout::step();
    let reduced = step >= 2 || w * 3 == h * 4 && pocket_ui::scaled_layout::grid() > 1;
    let brick_like = step < 2 && h < pocket_ui::media::SHORT_SCREEN_H && w * 3 == h * 4;
    let dense = bigger && step < 2 && h >= DENSE_H && f >= 2.0;
    if dense {
        let most = (w as f32 * DENSE_WIDE / t.body.w as f32).min((room - 12) as f32 / t.body.h as f32);
        let f = (f.ceil() + 0.5).min((most * 2.0).floor() / 2.0);
        return cabinet_tv::scale_for(w, room, f);
    }
    let f = if f < 2.0 {
        f
    } else if reduced {
        f.ceil()
    } else if brick_like {
        (f * 2.0).ceil() / 2.0
    } else {
        f.floor()
    };
    // Never more than a quarter of the width: the case out of the shelf needs the rest.
    cabinet_tv::scale_for(w / 4, room, f)
}

/// A square canvas `w` x `h` (the RG Rotate's and the RG CubeXX's 720x720 panel, laid out at 1440x1440): its TV (`share`
/// `SQUARE_TV`; a handheld game's handheld in its place `SQUARE_HAND`) in whole template pixels at `share` of the
/// height, at most what the showcase's `room` holds and never over the
/// scene's top (`above`: the lines from the board up to it; a library of short cases only, N64 and SNES boxes, has a
/// taller room than that, and the TV stood under the shelf's position arrows); None on every
/// other canvas. A quarter of the width, the rule of the wide screens, left it at 180x158 of the panel's 720 with half
/// the showcase empty over it (a hand test on the Rotate, 01.12.2026: the TV could be larger).
/// `paint_cabinet_tv` steps it back for the console beside it and the case out of the shelf.
pub(crate) fn square_scale(w: i32, h: i32, room: i32, above: i32, share: f32) -> Option<f32> {
    if w != h {
        return None;
    }
    let t = cabinet_tv::template();
    let f = (h as f32 * share / t.body.h as f32).floor().min(((room - 12).min(above) as f32 / t.body.h as f32).floor());
    cabinet_tv::scale_for(w, room, f)
}

/// The square's TV height as a share of its height (`square_scale`): seven template pixels on 1440 lines (567x497, 284x249
/// of the panel): the TV is as tall as the tallest box, which six pixels were not.
const SQUARE_TV: f32 = 0.35;
/// The box of a handheld game's handheld in the TV's place on the square, as a share of its height: six template pixels
/// (486x426, 243x213 of the panel; at seven a GBA stood twice the size of its box beside it, the owner chose six for the
/// handhelds on 01.12.2026). Never larger than the TV's place (`paint_cabinet_tv`).
const SQUARE_HAND: f32 = 0.30;

/// How much further the case out of the shelf keeps from the square's TV than the 28 px elsewhere (`paint_out`'s margin
/// less the 12 the showcase reaches under it): 64 of 1440 lines, 32 px of the panel. At 28 the box of a full shelf's
/// rightmost game stood all but touching the bigger TV (a rule from the TV work: the TV must not come too
/// close when a game on the right is selected). From a console beside it, low on the board, the usual 28.
const SQUARE_CLEAR: i32 = 36;

/// Screens this tall and taller painted natively are dense ones (`tv_scale`).
const DENSE_H: i32 = 1080;
/// A dense screen's TV is half a template pixel over the next whole one up from `SHARE` (the RG556's 3.34 to 4.5: 365 x
/// 320 px of 1080 lines; 4 too small, 5 too big; 01.12.2026 chose it over 4 and over filling the
/// showcase), a template pixel 4 and 5 screen pixels by turns as on the Brick.
/// A dense screen's TV is at most this share of its width (a quarter left the Mini V2's at 3 template pixels).
const DENSE_WIDE: f32 = 0.33;
/// A handheld in the TV's place may be this much wider than the TV (a GBA or a PSP is wider than tall: fitted into the
/// TV's box it stood at two thirds of its height), into the console's place (empty on a handheld's shelf). 1.5 made the
/// GBA twice its old size, its picture coarsely stretched.
const HAND_WIDE: f32 = 1.25;

/// The console beside the TV: its height as a share of the TV's, the gap between them, and how wide its place is against
/// its height (a SNES or PlayStation with its pad stands whole in it; wider ones, the PC Engine, a little lower).
const CONSOLE_H: f32 = 0.42;
const CONSOLE_GAP: i32 = 14;
const CONSOLE_WIDE: f32 = 2.35;
/// Consoles kept made (`TvState::console`): one per system a library has, so browsing it never makes one twice (8 made
/// them again on every move along a shelf of more systems; a few MB at most).
const CONSOLES_KEPT: usize = 32;
/// Handhelds' shadows kept made (`TvState::hand_shadow`): browsing between handheld systems made one in every frame that
/// changed the handheld (a blur over its whole area, the Cabinet's slowest frames on the RG35XX Plus, 0.6.0's p95 37.9 ms
/// against 0.5.1's 33.0 with a larger handheld).
const HAND_SHADOWS_KEPT: usize = 16;
/// The TV's shadow (also the console's and a handheld's, in their shapes): how far right and down, how soft, how dark.
const SHADOW: (i32, i32, i32, f32) = (10, 12, 18, 0.45);
/// The same for a picture's own shape.
const SHAPE: Shadow = Shadow { dx: SHADOW.0, dy: SHADOW.1, blur: SHADOW.2 };

/// Where the TV stands in a frame, the console beside it and a handheld in its place: worked out once
/// (`App::tv_place`), for what the frame lacks (`App::tv_missing`) and for painting it.
pub(crate) struct TvPlace {
    /// The case out of the shelf keeps this much further from the TV.
    clear_more: i32,
    /// The lower desk shows the selection's hardware.
    on_desk: bool,
    hand: Option<(&'static pocket_ui::system_art::Sprite, &'static pocket_ui::insert_scene::PlainDisplay)>,
    /// The TV's left edge and its size.
    px: i32,
    pw: i32,
    ph: i32,
    /// The console's place beside it (x, y, w, h).
    console: Option<(i32, i32, i32, i32)>,
    /// The box a handheld fits.
    hand_box: (i32, i32),
    model: cabinet_tv::TvModel,
    /// The TV's size (a template pixel's) and what its body is kept under.
    f: f32,
    key: (i32, usize),
}

/// What the TV's side of a frame lacks: made with the shelves' pictures (`App::plan_shelves`), kept by [`TvState::keep`].
pub(crate) enum TvMissing {
    Console { key: ConsoleKey, sprite: &'static pocket_ui::system_art::Sprite },
    HandShadow { key: (i32, usize), body: Rc<Body> },
}

/// The system's picture, the box it fits, the page's light.
type ConsoleKey = (usize, i32, i32, bool);

impl TvMissing {
    pub(crate) fn job(&self) -> Job<'_> {
        match self {
            TvMissing::Console { key: (_, w, h, lit), sprite } => Job::Console { sprite, w: *w, h: *h, glow: lit.then_some(ROOM_LIGHT), shadow: SHAPE },
            TvMissing::HandShadow { body, .. } => Job::HandShadow { body: &body.pic, shadow: SHAPE },
        }
    }
}

/// The console a game is played on, shown beside the TV: a home console with a picture of its own (`system_art`, the
/// player's colour). Not a handheld (it stands in the TV's place), not a computer, an arcade cabinet or a fantasy console.
fn console_beside(system: &str) -> Option<&'static pocket_ui::system_art::Sprite> {
    const NOT: &[&str] = &["arcade", "pc", "ports", "scummvm", "streaming", "pico-8", "tic-80", "j2me", "amiga", "c64", "zxspectrum", "atari800", "vectrex"];
    if system.is_empty() || cabinet_tv::handheld(system).is_some() || NOT.contains(&pocket_ui::system_art::canonical(system)) {
        return None;
    }
    pocket_ui::system_art::get(system)
}

impl App {
    /// A handheld's display picture for the console deck below (`app_console_deck`), made by the TV's thread and kept
    /// with its screens: Some(Some) ready, Some(None) the game has no picture, None not made yet (asked now; the thread's
    /// wake-up paints the deck again). `now` makes it here instead, for a picture painted once (a snapshot, the paused
    /// deck our player shows).
    pub(crate) fn deck_screen(&mut self, want: &Want, now: bool) -> Option<Option<Rc<Pic>>> {
        let data_dir = self.data_dir.clone();
        let tv = &mut self.cabinet.tv;
        // The same wake-up as the TV's, set before the loader is made: the loader keeps the one it was made with.
        if tv.wake.is_none() {
            let proxy = self.proxy.clone();
            tv.wake = Some(std::sync::Arc::new(move || {
                let _ = proxy.send_event(super::UserEvent::CabinetArt);
            }));
        }
        let loader = tv.loader.get_or_insert_with(|| match tv.wake.clone() {
            Some(wake) => Loader::with_wake(&data_dir, wake),
            None => Loader::new(&data_dir),
        });
        loader.poll();
        if now && loader.get(want).is_none() {
            loader.settle(want);
        }
        loader.get(want)
    }

    /// The place of the TV for the selected entry (`system`: empty for what is not a game) on a canvas `w` x `h`, standing
    /// on the top board whose top is at `board_y`; `room` the showcase's height. None: no TV in this frame.
    pub(crate) fn tv_place(&self, (w, h): (i32, i32), system: &str, board_y: i32, room: i32) -> Option<TvPlace> {
        // The look step's sample cabinet has no TV: it shows how the cases look. Nor with its Cozy extra off.
        if self.sample_cover.is_some() || !pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::CabinetTv) {
            return None;
        }
        let case_room = self.case_room(room);
        // The square keeps the case out of the shelf `SQUARE_CLEAR` further from its bigger TV (not from the low console).
        let above = board_y - super::app_cabinet::scene_top(h);
        let square = square_scale(w, h, room, above, SQUARE_TV);
        let clear_more = if square.is_some() { SQUARE_CLEAR } else { 0 };
        let mut f = tv_scale(w, h, room)?;
        // The console beside a dense screen's bigger TV (`DENSE_H`) would leave the case out of the shelf too little room (the Mini V2's
        // 1240 columns at 4 template pixels): a whole template pixel back at a time, never under the old size.
        let cw = w;
        let console_fits = |f: f32| {
            let ph = (cabinet_tv::template().body.h as f32 * f).round();
            let pw = (cabinet_tv::template().body.w as f32 * f).round() as i32;
            cw - super::app_cabinet::CAB_X - art::WALL - GAP - pw - CONSOLE_GAP - (ph * CONSOLE_H * CONSOLE_WIDE).round() as i32 >= case_room
        };
        if let Some(old) = tv_scale_with(w, h, room, false) {
            while f > old && !console_fits(f) {
                f = (f - 1.0).max(old);
            }
        }
        // The square (`square_scale`): as big as `SQUARE_TV` of its height, a whole template pixel back at a time while
        // the console that stood beside the usual TV would no longer fit (never under the usual size), or, where none fits
        // anyway, while the widest case out of the shelf would come closer than `SQUARE_CLEAR` more than elsewhere (`case_room`).
        if let Some(big) = square {
            let old = f;
            let console = console_fits(old);
            let clear = |f: f32| cw - super::app_cabinet::CAB_X - art::WALL - GAP - (cabinet_tv::template().body.w as f32 * f).round() as i32 >= case_room + clear_more;
            let mut g = big;
            while g > old && !(if console { console_fits(g) } else { clear(g) }) {
                g -= 1.0;
            }
            // Never under the old size, nor over the scene's top (a natively painted square's dense TV, `DENSE_H`, could be
            // taller than the room under the title block).
            f = g.max(old.min(big));
        }
        let fkey = (f * 100.0).round() as i32;
        // The TV's place: its size at this scale, at the board's right end. A handheld game's handheld stands in it.
        let t = cabinet_tv::template();
        let (pw, ph) = (((t.body.w as f32 * f).round() as i32).max(1), ((t.body.h as f32 * f).round() as i32).max(1));
        // The lower desk shows the selection's hardware (`deck_shows_console`): a home console's game keeps its TV up here
        // for the picture, the console itself stands below.
        let on_desk = self.deck_shows_console();
        let hand = cabinet_tv::handheld(system);
        let px = w - super::app_cabinet::CAB_X - art::WALL - GAP - pw;
        // The console's place beside the TV: the same on every shelf, so the cases out of the shelf keep clear of it
        // there too (a handheld's shelf leaves it empty); left out where the widest case would no longer have its room.
        let (bh, bw) = ((ph as f32 * CONSOLE_H).round() as i32, (ph as f32 * CONSOLE_H * CONSOLE_WIDE).round() as i32);
        let cx = px - CONSOLE_GAP - bw;
        let console = (cx >= case_room).then_some((cx, board_y - bh, bw, bh));
        // A handheld's box: the TV's height, and wider into the console's empty place where there is one (`HAND_WIDE`). On the
        // square a step smaller than the TV where that is bigger (`SQUARE_HAND`), in the TV's place, standing on the board.
        let fh = if square.is_some() { square_scale(w, h, room, above, SQUARE_HAND).map_or(f, |g| g.min(f)) } else { f };
        let (hpw, hph) = if fh < f { ((t.body.w as f32 * fh).round() as i32, (t.body.h as f32 * fh).round() as i32) } else { (pw, ph) };
        let hw = console.map_or(hpw, |_| ((hpw as f32 * HAND_WIDE).round() as i32).min(px + pw - cx));
        // The TV of the game's console era (`cabinet_tv::TvModel`), fitted into today's TV box.
        let model = cabinet_tv::TvModel::of(system);
        let key = if hand.is_some() { ((fh * 100.0).round() as i32 + 1000 * hw, hand.map_or(0, |(sp, _)| sp as *const _ as usize)) } else { (fkey, model as usize) };
        Some(TvPlace { clear_more, on_desk, hand, px, pw, ph, console, hand_box: (hw, hph), model, f, key })
    }

    /// The TV's body at its place, or the handheld's and true; the last few are kept.
    fn tv_body(&mut self, place: &TvPlace) -> (bool, Rc<Body>) {
        let bodies = &mut self.cabinet.tv.bodies;
        if let Some(i) = bodies.iter().position(|(k, _, _)| *k == place.key) {
            let kept = bodies.remove(i);
            let found = (kept.1, kept.2.clone());
            bodies.push(kept);
            return found;
        }
        let made = place.hand.and_then(|(sp, d)| cabinet_tv::handheld_body(sp, d.at, d.fuzz, d.lit, place.hand_box.0, place.hand_box.1));
        let lcd = made.is_some();
        let body = Rc::new(made.unwrap_or_else(|| cabinet_tv::body_for(place.model, place.f)));
        if bodies.len() >= HAND_SHADOWS_KEPT {
            bodies.remove(0);
        }
        bodies.push((place.key, lcd, body.clone()));
        (lcd, body)
    }

    /// The picture `system`'s console beside the TV, or the shadow of its handheld in the TV's place, when this frame shows
    /// it and it is not made yet.
    pub(crate) fn tv_missing(&mut self, place: &TvPlace, system: &str, now: Instant) -> Option<TvMissing> {
        if place.on_desk || self.console_beside_shows(now) <= 0.0 {
            return None;
        }
        let (lcd, body) = self.tv_body(place);
        let tv = &self.cabinet.tv;
        if lcd {
            let key = place.key;
            return tv.hand_shadow.iter().all(|(k, _)| *k != key).then_some(TvMissing::HandShadow { key, body });
        }
        let (sprite, key) = Self::console_shown(place, system)?;
        tv.console.iter().all(|(k, ..)| *k != key).then_some(TvMissing::Console { key, sprite })
    }

    /// The console standing beside the TV, and what its picture is kept under.
    fn console_shown(place: &TvPlace, system: &str) -> Option<(&'static pocket_ui::system_art::Sprite, ConsoleKey)> {
        let (_, _, bw, bh) = place.console?;
        let sprite = console_beside(system)?;
        Some((sprite, (sprite as *const _ as usize, bw, bh, !pocket_ui::palette::pal().is_light())))
    }

    /// The TV at its place (`tv_place`) for the selected entry (`system`, `rom`: empty for what is not a game; `cover` its
    /// box art), standing on the top board whose top is at `board_y`. Sets `left` for `paint_out`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_cabinet_tv(&mut self, c: &mut Canvas, place: Option<TvPlace>, system: &str, rom: &Path, cover: Option<PathBuf>, board_y: i32, now: Instant) {
        self.cabinet.tv.left = None;
        self.cabinet.tv.place = None;
        self.cabinet.tv.at = None;
        self.cabinet.tv.drawn = None;
        self.cabinet.tv.console_place = None;
        self.cabinet.tv.console_at = None;
        let Some(place) = place else { return };
        let TvPlace { clear_more, on_desk, hand, px, pw, ph, console: console_place, key, .. } = place;
        // A handheld game while the desk shows its handheld, the game's picture lit in the handheld's own display: nothing
        // stands on the board, no TV and no second handheld. The places stay as on every shelf, so the case out of the
        // shelf, the era lamp and the seasons' pieces never move with the selection; nothing plays there unseen.
        if on_desk && hand.is_some() {
            let tv = &mut self.cabinet.tv;
            tv.hide();
            tv.place = Some((px, board_y - ph, pw, ph));
            tv.console_place = console_place;
            tv.left = Some(console_place.map_or(px - clear_more, |(cx, ..)| cx));
            tv.placed_for = (c.w, c.h);
            return;
        }
        let (lcd, body) = self.tv_body(&place);
        if self.cabinet.tv.body.as_ref().is_none_or(|(k, _)| *k != key) {
            self.cabinet.tv.body = Some((key, body.clone()));
            self.cabinet.tv.handheld = lcd;
            self.cabinet.tv.frame = None;
        }
        // Warm the chassis's half copy once at its screen alignment so `tv.compose` only patches the glass cells.
        if c.n() == 2 {
            let bx = if body.pic.w > pw { px + pw - body.pic.w } else { px + (pw - body.pic.w) / 2 };
            let by = board_y - body.pic.h;
            let (_, _, fx, fy) = c.cell(bx, by);
            let _ = body.pic.half(fx, fy);
        }
        let (_, _, gw, gh) = body.glass;
        let played_mode = pocket_ui::look_settings::tv_played();
        let want = Want { system: system.to_string(), rom: rom.to_path_buf(), cover, w: gw, h: gh, lcd, console_fallback: !on_desk && !lcd, quad: body.quad, played: played_mode };
        let inline = self.cabinet.inline;
        let data_dir = self.data_dir.clone();
        let allow_showcase = showcase_allowed_for(self.play_evidence(rom).ever_played(), played_mode)
            && !self.pocket_tv.is_active()
            && !self.pocket_tv_ui.has_active_or_pending_showcase();
        // After dark: the TV's warm light on the board, the shelves and their cases round it (`tv_glow`), under the TV.
        let glow = self.cabinet.room.tv_dark * if pocket_ui::palette::pal().is_light() { 0.5 } else { 1.0 };
        // The console beside the TV, or the handheld in its place, while the Cozy scene has it in front: dark and out.
        let shows = if on_desk { 0.0 } else { self.console_beside_shows(now) };
        let tv = &mut self.cabinet.tv;
        if tv.wake.is_none() {
            let proxy = self.proxy.clone();
            tv.wake = Some(std::sync::Arc::new(move || {
                let _ = proxy.send_event(super::UserEvent::CabinetArt);
            }));
        }
        // The new game's picture once it is made; until then the last one stays on the glass.
        tv.select(want.clone(), &data_dir, inline, now);
        // The showcase: the real game on the glass after a rest (`pocket_ui::showcase`).
        if !inline {
            if !allow_showcase { tv.showcase_stop(); }
            showcase_step_with(tv, &want, &data_dir, now, pocket_ui::showcase::enabled() && allow_showcase);
        }
        let mut lap = super::app_cabinet::thread_cpu();
        let pic = tv.compose(&body, now);
        self.cabinet.timing.part("tv compose", &mut lap);
        // A handheld wider than the TV stands at the TV's right edge, its left in the console's empty place.
        let x = if pic.w > pw { px + pw - pic.w } else { px + (pw - pic.w) / 2 };
        let y = board_y - pic.h;
        // The place stays the TV's on every shelf: a wider handheld reaches only into the console's place (`hw`), which the
        // case keeps clear of as well.
        tv.left = Some(px - clear_more);
        tv.place = Some((px, board_y - ph, pw, ph));
        tv.placed_for = (c.w, c.h);
        tv.at = Some((x, y));
        tv.drawn = Some((x, y, pic.w, pic.h));
        if glow > 0.0 && !lcd {
            let (gx, gy, _, _) = body.glass;
            let centre = (x + gx + gw / 2, y + gy + gh / 2);
            if let Some(i) = tv.glows.iter().position(|g| g.is_for(centre, pw, (c.w, c.h), 0, glow)) {
                let last = tv.glows.len() - 1;
                if i != last {
                    let entry = tv.glows.remove(i);
                    tv.glows.push(entry);
                }
            } else {
                if tv.glows.len() >= 8 {
                    tv.glows.remove(0);
                }
                tv.glows.push(pocket_ui::tv_glow::Glow::new(centre, pw, (c.w, c.h), 0, glow));
            }
            if let Some(g) = tv.glows.last_mut() {
                g.paint(c);
            }
        }
        self.cabinet.timing.part("tv glow", &mut lap);
        if let Some(p) = console_place {
            tv.console_place = Some(p);
            tv.left = Some(p.0);
        }
        let (sdx, sdy, blur, dark) = SHADOW;
        // Made with the shelves' pictures (`tv_missing`); here only where the shelves were painted from a kept picture.
        let console = Self::console_shown(&place, system).filter(|_| !lcd && shows > 0.0).and_then(|(sprite, key)| {
            tv.console_kept(key).or_else(|| {
                let missing = TvMissing::Console { key, sprite };
                let made = shelf_bake::make(&mut self.text, &missing.job());
                tv.keep(&missing, made);
                tv.console_kept(key)
            })
        });
        if let (Some((cp, shadow)), Some((cx, _, bw, _))) = (console, tv.console_place) {
            // At the right end of its place, by the TV, standing on the board.
            let (x, y) = (cx + bw - cp.w, board_y - cp.h);
            shadow.paint(c, x, y, dark * shows, (0, c.h));
            art::blit(c, &cp, x, y, (256.0 * shows) as u32, (0, c.h));
            // Recorded while it stands there fully; going dark it is on its way into the scene.
            if shows >= 1.0 {
                pocket_ui::scene_check::put_pic("the console beside the TV", &cp, x, y, pocket_ui::scene_check::Rests::Settled, true);
            }
            tv.console_at = Some((x, y, cp.w, cp.h));
        }
        self.cabinet.timing.part("tv console", &mut lap);
        if lcd && shows <= 0.0 {
            // The handheld is in the scene, in front: its place by the board stays empty meanwhile.
            return;
        }
        if lcd {
            // A handheld is no box: its shadow in its shape.
            let shadow = tv.hand_shadow_kept(key).or_else(|| {
                let missing = TvMissing::HandShadow { key, body: body.clone() };
                let made = shelf_bake::make(&mut self.text, &missing.job());
                tv.keep(&missing, made);
                tv.hand_shadow_kept(key)
            });
            self.cabinet.timing.part("tv hand shadow made", &mut lap);
            if let Some(shadow) = shadow {
                shadow.paint(c, x, y, dark * shows, (0, c.h));
            }
        } else {
            art::soft_shadow(c, x + sdx, y + sdy, pic.w - 4, pic.h - sdy, blur, dark, (0, c.h));
        }
        self.cabinet.timing.part(if lcd { "tv hand shadow" } else { "tv soft shadow" }, &mut lap);
        art::blit(c, &pic, x, y, if lcd { (256.0 * shows) as u32 } else { 256 }, (0, c.h));
        self.cabinet.timing.part("tv blit", &mut lap);
        // Its power light once it stands there whole (`frame_led`).
        if lcd && shows >= 1.0 {
            paint_hand_light(c, tv, system, &pic, x, y, now);
        }
        if !lcd || shows >= 1.0 {
            pocket_ui::scene_check::put_pic(if lcd { "the handheld in the TV's place" } else { "the TV" }, &pic, x, y, pocket_ui::scene_check::Rests::Settled, true);
        }
    }
}

/// The power light of the handheld standing in the TV's place, where its picture has one (`insert_scene::PlainDisplay::led`):
/// lit as the original's for the battery now (Power lights, `frame_led`), steadily, as the Cabinet is painted only when
/// something changes (a low PSP's light glows orange here, it blinks on the game's frame); Power lights off: steadily on.
fn paint_hand_light(c: &mut Canvas, tv: &mut TvState, system: &str, pic: &art::Pic, x: i32, y: i32, now: Instant) {
    use pocket_ui::frame_led;
    let shown = pocket_ui::insert_scene::scene_system(system);
    let Some((fx, fy)) = pocket_ui::insert_scene::plain_display(shown).and_then(|d| d.led) else { return };
    let model = frame_led::Model::of_system(pocket_ui::system_art::picture_id(shown));
    let look = if frame_led::live() {
        let clock = tv.hand_light.get_or_insert_with(|| frame_led::Clock::new(pocket_ui::battery::dir(), model));
        clock.set_model(model);
        clock.still(now)
    } else {
        model.steady()
    };
    let r = (pic.w as f32 / 55.0).clamp(2.0, 6.0);
    frame_led::paint_dot(c, x as f32 + fx * pic.w as f32, y as f32 + fy * pic.h as f32, r, look);
}

/// Whether the Cabinet's TV may play live showcase for a game with `ever_played` under `played_mode`:
/// always for unplayed games, and for already-played games when `Played games on TV` is set to `Playing`.
pub(crate) fn showcase_allowed_for(ever_played: bool, played_mode: pocket_ui::look_settings::TvPlayed) -> bool {
    played_mode == pocket_ui::look_settings::TvPlayed::Playing || !ever_played
}

/// The same game on the same glass, whatever its box art: box art found while the TV plays must not restart it.
fn same_game(a: &Want, b: &Want) -> bool {
    a.system == b.system && a.rom == b.rom && a.w == b.w && a.h == b.h && a.played == b.played
}

/// One frame's turn of the showcase for the game on the glass: start a run after the rest, take its newest screen,
/// end it after `showcase::live()`.
/// `showcase_step` with the switch given (`showcase::enabled`): off, no run is started, now or later.
fn showcase_step_with(tv: &mut TvState, want: &Want, data_dir: &Path, now: Instant, enabled: bool) {
    use pocket_ui::showcase;
    if let Some(live) = &mut tv.live {
        if !same_game(&live.want, want) {
            tv.showcase_stop();
        } else if matches!(live.child.try_wait(), Ok(Some(_)) | Err(_)) {
            let dead = tv.live.take().unwrap();
            showcase::clear(&[&dead.file, &showcase::hand_state(&dead.file), &showcase::hand_frame(&dead.file)]);
            tv.played = Some(want.clone());
        } else if now.duration_since(live.started) >= showcase::live() {
            tv.showcase_stop();
            tv.played = Some(want.clone());
        } else if let Some(pic) = live.reader.take() {
            let first = live.pic.is_none();
            // A tilted handheld's glass: the live picture tilts with it, as the still does.
            let warp = tv.body.as_ref().and_then(|(_, b)| b.warp.as_ref().filter(|m| m.len() == pic.px.len()));
            let pic = Rc::new(match warp {
                Some(map) => cabinet_tv::warp_with(&pic, map),
                None => pic,
            });
            live.pic = Some(pic.clone());
            live.frames += 1;
            // The TV turns on: the still picture crossfades into the running game.
            if first && pocket_ui::motion::allowed(pocket_ui::motion::Kind::Fade) {
                tv.prev = Some(tv.shown.as_ref().and_then(|(_, p)| p.clone()));
                tv.since = Some(now);
            }
        }
        return;
    }
    if !enabled || tv.played.as_ref().is_some_and(|p| same_game(p, want)) {
        return;
    }
    let Some((_, since)) = tv.rest.as_ref().filter(|(w, _)| same_game(w, want)) else { return };
    if now.duration_since(*since) < showcase::DWELL {
        return;
    }
    if tv.plays.as_ref().is_none_or(|(w, _)| !same_game(w, want)) {
        // In Saved mode (default), a played game keeps showing the player's own last moment;
        // in Playing mode, played games use the same live view as unplayed games.
        let allow_with_moment = want.played == pocket_ui::look_settings::TvPlayed::Playing;
        let plays = showcase::system_plays(&want.system)
            && (allow_with_moment || pocket_ui::launch_picture::source(data_dir, &want.system, &want.rom).is_none())
            && Path::new(super::host_bin()).is_file()
            && showcase::core_for(&want.system, &want.rom).is_some();
        tv.plays = Some((want.clone(), plays));
    }
    if tv.plays.as_ref().is_some_and(|(_, p)| *p) {
        // The run comes from a thread (pocket-core is copied into memory first, `showcase::command`).
        if tv.starting.is_some() {
            tv.poll_starting(now);
            return;
        }
        if !tv.orphans.is_empty() || !tv.reap.is_empty() {
            tv.reap(now);
            return;
        }
        let Some(core) = showcase::core_for(&want.system, &want.rom) else { return };
        let file = showcase::next_frame_file(std::process::id());
        showcase::clear(&[&file, &showcase::hand_state(&file), &showcase::hand_frame(&file)]);
        let (tx, rx) = std::sync::mpsc::channel();
        let (bin, out, w, data) = (PathBuf::from(super::host_bin()), file.clone(), want.clone(), data_dir.to_path_buf());
        std::thread::spawn(move || {
            let origin = showcase::Origin::of(&data, &out, &w.system, &w.rom, &core).ok();
            let log = std::fs::OpenOptions::new().create(true).append(true).open(std::env::temp_dir().join("pocket-showcase.log"));
            let mut spawn = showcase::command(&bin);
            let cmd = &mut spawn.cmd;
            cmd.arg("--showcase").arg(&core).arg(&w.rom).arg("--system").arg(&w.system).arg("--out").arg(&out);
            cmd.arg("--size").arg(format!("{}x{}", w.w, w.h)).arg("--seconds").arg(format!("{}", showcase::live().as_secs() + 2));
            cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
            cmd.stdout(log.map_or_else(|_| std::process::Stdio::null(), std::process::Stdio::from));
            // Not a game: the trace and the frame dump stay pocket-ui's and the game's.
            cmd.env_remove("POCKETUI_TRACE").env_remove("POCKETUI_FRAME_DUMP");
            let child = cmd.spawn().map_err(|e| eprintln!("showcase: {e}")).ok();
            drop(spawn);
            let _ = tx.send(child.map(|c| (c, core, origin)));
        });
        tv.starting = Some((want.clone(), file, rx));
    }
}

impl App {
    /// A frame for the TV's showcase alone: painted over the last whole frame when nothing else asked for one
    /// (`paint_tv_partial`).
    pub(crate) fn request_tv_redraw(&self) {
        if self.screen_unseen() {
            return;
        }
        TV_REDRAW.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// Only the TV may be painted this frame: the showcase plays on a TV the last whole frame showed, and nothing
    /// else asked for a frame. Takes the requests either way.
    pub(crate) fn tv_partial_frame(&self) -> bool {
        let full = FULL_REDRAW.swap(false, std::sync::atomic::Ordering::Relaxed);
        let tv = TV_REDRAW.swap(false, std::sync::atomic::Ordering::Relaxed);
        let t = &self.cabinet.tv;
        tv && !full && self.pending_launch.is_none() && t.at.is_some() && t.body.is_some() && t.live.as_ref().is_some_and(|l| t.rest.as_ref().is_some_and(|(w, _)| same_game(w, &l.want)))
    }

    /// The TV alone over the last whole frame: its newest screen, where it stood.
    pub(crate) fn paint_tv_partial(&mut self, c: &mut Canvas) {
        let now = Instant::now();
        let data_dir = self.data_dir.clone();
        let played_mode = pocket_ui::look_settings::tv_played();
        let allow_showcase = self.cabinet.tv.live.as_ref().is_some_and(|l| showcase_allowed_for(self.play_evidence(&l.want.rom).ever_played(), played_mode))
            && !self.pocket_tv.is_active()
            && !self.pocket_tv_ui.has_active_or_pending_showcase();
        let tv = &mut self.cabinet.tv;
        let (Some((x, y)), Some(body), Some(want)) = (tv.at, tv.body.as_ref().map(|(_, b)| b.clone()), tv.live.as_ref().map(|l| l.want.clone())) else { return };
        if !allow_showcase { tv.showcase_stop(); }
        showcase_step_with(tv, &want, &data_dir, now, pocket_ui::showcase::enabled() && allow_showcase);
        let pic = tv.compose(&body, now);
        art::blit(c, &pic, x, y, 256, (0, c.h));
        if tv.handheld {
            paint_hand_light(c, tv, &want.system, &pic, x, y, now);
        }
    }

    /// When the event loop must look at the showcase again (`about_to_wait`): the end of a rest on a game, or the
    /// next screen of a run. Stops the run when the Cabinet is not what the player sees.
    pub(crate) fn showcase_tick(&mut self, now: Instant) -> Option<Instant> {
        let tv = &mut self.cabinet.tv;
        tv.reap(now);
        let seen = self.theme == super::Theme::Cabinet
            && self.screen != super::Screen::Crate
            && self.shelf_in_front()
            && !self.pocket_tv.is_active()
            && !self.pocket_tv_ui.has_active_or_pending_showcase()
            && self.running.is_none()
            && self.pending_launch.is_none()
            && self.launch_at.is_none()
            && self.sleep.state() == pocket_ui::sleep::State::Awake;
        let tick = now + std::time::Duration::from_millis(16);
        // The picture growing out of the TV after A: a frame each tick until it has grown; gone with the start.
        if self.launch_at.is_none() {
            self.cabinet.tv.grow = None;
        }
        let growing = self.cabinet.tv.grow.as_mut().is_some_and(|g| g.poll(pocket_ui::frame_clock::now()));
        if growing {
            self.request_redraw();
        }
        let tv = &mut self.cabinet.tv;
        if !seen {
            tv.showcase_stop();
            let waiting = !tv.reap.is_empty() || !tv.orphans.is_empty();
            return (growing || waiting).then(|| if growing { tick } else { now + std::time::Duration::from_millis(100) });
        }
        if tv.starting.is_some() {
            tv.poll_starting(now);
            if tv.starting.is_some() {
                return Some(tick);
            }
        }
        if let Some(live) = &mut tv.live {
            // A new screen, or the end of the run: one frame.
            if now.duration_since(live.started) >= pocket_ui::showcase::live() {
                self.request_redraw();
            } else if live.reader.fresh() {
                self.request_tv_redraw();
            }
            return Some(tick);
        }
        if !pocket_ui::showcase::enabled() {
            return None;
        }
        let (want, since) = tv.rest.clone()?;
        if tv.played.as_ref().is_some_and(|p| same_game(p, &want)) || tv.plays.as_ref().is_some_and(|(w, p)| same_game(w, &want) && !p) {
            return None;
        }
        let due = since + pocket_ui::showcase::DWELL;
        if now >= due {
            if !tv.dwell_asked {
                tv.dwell_asked = true;
                self.request_redraw();
            }
            return None;
        }
        Some(due)
    }
}

/// How long A waits for the game's own picture before the TV's picture grows on its own (the run ended meanwhile).
const HAND_WAIT: std::time::Duration = std::time::Duration::from_millis(400);
/// How long pocket-core holds the game still at most: the grow tells it sooner (`startup::skip_hold`).
pub(crate) const HAND_HOLD: std::time::Duration = std::time::Duration::from_millis(1500);

impl Grow {
    /// Takes the game's picture once it is there; true while frames are wanted (waiting for it, or growing).
    fn poll(&mut self, now: Instant) -> bool {
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(game) => {
                    self.game = game;
                    self.rx = None;
                    self.began = Some(now);
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.rx = None;
                    self.began = Some(now);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) if now.duration_since(self.asked) >= HAND_WAIT => {
                    self.rx = None;
                    self.began = Some(now);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        // Grown: pocket-core may show the game now, whether or not a frame was painted at the very end (13.11.2026 on
        // the H700 a grow whose last frame fell before its end left pocket-core held to its 1.5 s limit).
        let grown = self.began.is_some_and(|b| now.duration_since(b) >= self.long);
        if grown && !self.told {
            self.told = true;
            pocket_ui::startup::skip_hold();
            pocket_ui::trace::step("showcase grown");
        }
        !self.over(now)
    }

    /// The grow has run its course (grown, and the last frames painted): the game is on screen, and whatever pocket-ui
    /// paints now (the pause menu on HOME) is not the kept shelf with the grow over it. False until it has begun.
    pub(crate) fn over(&self, now: Instant) -> bool {
        self.began.is_some_and(|b| now.duration_since(b) >= self.long + std::time::Duration::from_millis(40))
    }

    /// How far it has grown, 0 (the glass) to 1 (where the game draws), eased.
    pub(crate) fn at(&self, now: Instant) -> f32 {
        let Some(b) = self.began else { return 0.0 };
        if self.long.is_zero() {
            return 1.0;
        }
        let x = (now.duration_since(b).as_secs_f32() / self.long.as_secs_f32()).min(1.0);
        x * x * (3.0 - 2.0 * x)
    }

    /// The picture's rectangle at `g` (`at`): from the glass to the game's place (the glass, without one).
    pub(crate) fn rect(&self, g: f32) -> (i32, i32, i32, i32) {
        let to = self.game.as_ref().map_or(self.from, |(_, p)| (p.x, p.y, p.img.w as i32, p.img.h as i32));
        let l = |a: i32, b: i32| a + ((b - a) as f32 * g).round() as i32;
        (l(self.from.0, to.0), l(self.from.1, to.1), l(self.from.2, to.2).max(1), l(self.from.3, to.3).max(1))
    }
}

/// `px` (`w` x `h`, 0RGB) at the rectangle `r` on `c`, nearest neighbour, `alpha` 0-255.
fn blit_scaled(c: &mut Canvas, px: &[u32], w: u32, h: u32, r: (i32, i32, i32, i32), alpha: u32) {
    if alpha == 0 || w == 0 || h == 0 {
        return;
    }
    let (x0, x1) = (r.0.max(0), (r.0 + r.2).min(c.w));
    if c.n() != 1 {
        // Painted natively (docs/dev/native-paint.md): the four design pixels of each screen pixel as below, averaged.
        let (y0, y1) = (r.1.max(0), (r.1 + r.3).min(c.h));
        return art::cells_over(c, x0, x1, y0, y1, |x, y, bg| {
            let sy = ((y - r.1) as u64 * h as u64 / r.3 as u64).min(h as u64 - 1) as usize;
            let sx = ((x - r.0) as u64 * w as u64 / r.2 as u64).min(w as u64 - 1) as usize;
            let s = px[sy * w as usize + sx];
            if alpha >= 255 { s } else { pocket_ui::gfx::mix(bg, s, alpha) }
        });
    }
    for y in r.1.max(0)..(r.1 + r.3).min(c.h) {
        let sy = ((y - r.1) as u64 * h as u64 / r.3 as u64).min(h as u64 - 1) as usize;
        let src = &px[sy * w as usize..(sy + 1) * w as usize];
        let row = (y * c.w) as usize;
        for x in x0..x1 {
            let sx = ((x - r.0) as u64 * w as u64 / r.2 as u64).min(w as u64 - 1) as usize;
            let d = &mut c.pixels_mut()[row + x as usize];
            *d = if alpha >= 255 { src[sx] | 0xff00_0000 } else { pocket_ui::gfx::mix(*d, src[sx], alpha) };
        }
    }
}

impl App {
    /// A on the Cabinet's playing TV, for `path` about to start on pocket-core with `core`: the run hands over (its
    /// state and its picture, `showcase::headless`) and the picture starts to grow out of the TV. False when the game
    /// can't go on from the TV (nothing playing yet, another core, a save of its own): it starts the usual way.
    pub(crate) fn showcase_hand_over(&mut self, path: &Path, core: &str) -> bool {
        // A game still in the shop's film starts with the film tearing off, whatever the TV played (`tear_wrap`).
        let sealed = self.sealed(path);
        let tv = &mut self.cabinet.tv;
        let (Some(live), Some((x, y)), Some((_, body))) = (tv.live.as_ref(), tv.at, tv.body.as_ref()) else { return false };
        let Some(pic) = live.pic.clone() else { return false };
        if live.want.rom != path {
            return false;
        }
        let now = pocket_ui::showcase::Origin::of(&self.data_dir, &live.file, &live.want.system, path, &pocket_ui::store::core_path(core));
        if let Some(why) = pocket_ui::showcase::usual_way(live.origin.as_ref(), &now, sealed) {
            println!("showcase: A starts {} the usual way ({why})", path.display());
            return false;
        }
        let (gx, gy, gw, gh) = body.glass;
        let from = (x + gx, y + gy, gw, gh);
        let Some(Live { want, child, file, origin: Some(origin), .. }) = tv.live.take() else { return false };
        // Back on the shelf the game shows the player's own last moment.
        tv.played = Some(want.clone());
        let long = if pocket_ui::motion::allowed(pocket_ui::motion::Kind::Fade) { pocket_ui::showcase::GROW } else { std::time::Duration::ZERO };
        if !self.install_showcase_handover(want.system, path, child, file, origin, from, pic, long) {
            return false;
        }
        println!("showcase: A goes on with {} from the TV", path.display());
        true
    }

    /// Hands over a running `pocket-core --showcase` child (Cabinet TV or Pocket TV) via `SIGUSR1` into `Grow`
    /// so `pocket-core` continues immediately from the handed-over state with 500 ms smoothstep audio fade-in.
    /// Returns `false` if the child has already exited or `SIGUSR1` failed, so callers fall back to normal launch.
    pub(crate) fn install_showcase_handover(
        &mut self,
        system: String,
        path: &Path,
        mut child: std::process::Child,
        file: PathBuf,
        origin: pocket_ui::showcase::Origin,
        from: (i32, i32, i32, i32),
        pic: Rc<Pic>,
        long: std::time::Duration,
    ) -> bool {
        let (data_dir, view) = (self.data_dir.clone(), self.screen_size());
        let (state, frame) = (pocket_ui::showcase::hand_state(&file), pocket_ui::showcase::hand_frame(&file));
        // The run writes its state and picture and ends (`showcase::headless`); not TERM, which would end it bare.
        if !pocket_ui::showcase::signal_handover(&mut child) {
            pocket_ui::showcase::clear(&[&file, &state, &frame]);
            self.cabinet.tv.reap.push((child, Instant::now()));
            return false;
        }
        pocket_ui::showcase::clear(&[&file]);
        self.cabinet.tv.reap.push((child, Instant::now()));
        // The game's picture where pocket-core will draw it (`launch_picture::placement`), off the frame.
        let (tx, rx) = std::sync::mpsc::channel();
        let (rom, run) = (path.to_path_buf(), origin.clone());
        std::thread::spawn(move || {
            let t = Instant::now();
            while !frame.exists() && t.elapsed() < HAND_WAIT {
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            let img = pocket_ui::showcase::read_hand_frame(&frame, &run);
            pocket_ui::showcase::clear(&[&frame]);
            let game = img.map(|img| {
                let v = pocket_ui::video::VideoSettings::load(&data_dir, &system, &rom);
                let turns = v.orientation.turns() & 3;
                let src = pocket_ui::launch_picture::Source::Resume(PathBuf::new());
                let frames = pocket_ui::bezel::frame_dirs(&data_dir, &pocket_ui::hostsys::bios_dir());
                let placing = v.placing_on(&system, &frames, view);
                let r = pocket_ui::launch_picture::placement(&src, &system, img.w, img.h, Some((placing, turns)), view.0, view.1);
                let img = if turns != 0 {
                    let (w, h, px) = pocket_ui::video::turn_pixels(img.w, img.h, &img.px, turns);
                    pocket_ui::image::Image { w, h, px }
                } else {
                    img
                };
                let scaled = pocket_ui::launch_picture::scaled(&img, r.w, r.h);
                (img, pocket_ui::launch_picture::Prepared { rom: rom.clone(), x: r.x as i32, y: r.y as i32, img: scaled })
            });
            let _ = tx.send(game);
        });
        let now = pocket_ui::frame_clock::now();
        self.cabinet.tv.grow = Some(Grow { rom: path.to_path_buf(), state, origin, from, tv: pic, rx: Some(rx), game: None, asked: now, began: None, long, told: false, kept: None });
        // Hide any lingering shelf toast once the TV grow launch scene takes over the screen.
        self.toast = None;
        self.toast_over_page = false;
        true
    }

    /// Right before the game starts: whether it may still go on from the TV (`showcase::untouched`), with a save or a patch
    /// that came while the picture grew. If not, it starts the usual way, and what the run handed over goes.
    pub(crate) fn hand_over_stands(&mut self, system: &str, path: &Path, core: &str) -> bool {
        let Some(g) = &self.cabinet.tv.grow else { return false };
        let now = pocket_ui::showcase::Origin::of(&self.data_dir, &g.state, system, path, &pocket_ui::store::core_path(core));
        let Some(why) = pocket_ui::showcase::usual_way(Some(&g.origin), &now, false) else { return true };
        println!("showcase: {} doesn't go on from the TV after all ({why})", path.display());
        self.forget_hand_over();
        // It was to stand still until the picture had grown.
        pocket_ui::startup::skip_hold();
        false
    }

    /// No game goes on from the TV: neither its picture nor what the run handed over is wanted.
    pub(crate) fn forget_hand_over(&mut self) {
        if let Some(g) = self.cabinet.tv.grow.take() {
            pocket_ui::showcase::discard(g.state);
        }
    }

    /// The grow over the shelf while the game starts (in place of the launch fade): the shelf goes dark, the picture
    /// moves from the glass to the game's place, the TV's look giving way to the game's pixels. Once grown, pocket-core
    /// may show the game (`startup::skip_hold`), which covers this same picture. False: no grow for this start.
    pub(crate) fn paint_showcase_grow(&mut self, c: &mut Canvas) -> bool {
        let now = pocket_ui::frame_clock::now();
        let running = self.running.as_ref().map(|r| r.path.clone()).or_else(|| self.pending_launch.as_ref().map(|p| p.run.path.clone()));
        if !self.cabinet.tv.grow.as_ref().is_some_and(|g| running.as_ref() == Some(&g.rom) && !g.over(now)) {
            return false;
        }
        // The screen's pixels as they are (a quarter of the design pixels when painted natively), put back as they are.
        if let Some(g) = self.cabinet.tv.grow.as_mut().filter(|g| g.kept.is_none()) {
            g.kept = Some((c.w, c.h, c.pixels().to_vec()));
        }
        self.paint_grow_over(c, now);
        true
    }

    /// A grow frame over the kept shelf (`paint`'s first step); false when there is none to start from yet.
    pub(crate) fn paint_grow_on_kept(&mut self, c: &mut Canvas) -> bool {
        let running = self.running.as_ref().map(|r| r.path.clone()).or_else(|| self.pending_launch.as_ref().map(|p| p.run.path.clone()));
        let now = pocket_ui::frame_clock::now();
        // Not once it is over: the game runs, and the pause menu (HOME) must be painted, not the shelf kept for the grow.
        let Some(g) = self.cabinet.tv.grow.as_ref().filter(|g| running.as_ref() == Some(&g.rom) && !g.over(now)) else { return false };
        let Some((_, _, px)) = g.kept.as_ref().filter(|(w, h, px)| (*w, *h) == (c.w, c.h) && px.len() == c.pixels().len()) else { return false };
        c.pixels_mut().copy_from_slice(px);
        self.paint_grow_over(c, now);
        true
    }

    /// The grow at `now` over what `c` shows (`paint_showcase_grow`; the bench paints it over the shelf itself).
    pub(crate) fn paint_grow_over(&mut self, c: &mut Canvas, now: Instant) {
        let Some(g) = self.cabinet.tv.grow.as_mut() else { return };
        g.poll(now);
        let k = g.at(now);
        c.fade((k * 255.0) as u8);
        let r = g.rect(k);
        if let Some((img, _)) = &g.game {
            blit_scaled(c, &img.px, img.w, img.h, r, 255);
        }
        // The TV's look (its glass, scanlines) gives way in the first part of the grow.
        let tv_alpha = if g.game.is_none() { 255 } else { ((1.0 - k / 0.45).max(0.0) * 255.0) as u32 };
        blit_scaled(c, &g.tv.px, g.tv.w as u32, g.tv.h as u32, r, tv_alpha);
    }
}

impl App {
    /// The hand-over part of `bench_showcase` (POCKETUI_SHOWCASE_HAND).
    fn bench_hand(&mut self, w: u32, h: u32, scaler: &mut pocket_ui::scaled_layout::ScaledFrame, buf: &mut [u32], output: &mut [u32], dir: Option<&Path>) {
        let panel = super::snapshot_panel_dims();
        let Some((rom, system, core)) = self.cabinet.tv.live.as_ref().map(|l| {
            let name = l.core.file_stem().and_then(|s| s.to_str()).unwrap_or_default().trim_end_matches("_libretro").to_string();
            (l.want.rom.clone(), l.want.system.clone(), name)
        }) else {
            println!("bench-showcase-hand none: the run had ended");
            return;
        };
        let asked = Instant::now();
        if !self.showcase_hand_over(&rom, &core) {
            println!("bench-showcase-hand refused: {} on {core}", rom.display());
            return;
        }
        let cpu = || pocket_ui::run_ahead::thread_cpu_ms();
        let (mut times, mut shots, mut waited_ms) = (Vec::new(), 0, None);
        while asked.elapsed() < std::time::Duration::from_secs(3) {
            let now = Instant::now();
            let t = cpu();
            // As on the device: the shelf painted once, then each frame from the one kept (`paint_grow_on_kept`).
            let painted = |app: &mut App, c: &mut Canvas| {
                app.paint_in_appearance(c, &mut |app, c| {
                    let kept = app.cabinet.tv.grow.as_ref().and_then(|g| g.kept.as_ref()).filter(|(w, h, p)| (*w, *h) == (c.w, c.h) && p.len() == c.pixels().len()).map(|(_, _, p)| p.clone());
                    match kept {
                        Some(p) => c.pixels_mut().copy_from_slice(&p),
                        None => {
                            app.paint(c);
                            if let Some(g) = app.cabinet.tv.grow.as_mut() {
                                g.kept = Some((c.w, c.h, c.pixels().to_vec()));
                            }
                        }
                    }
                    app.paint_grow_over(c, now);
                });
            };
            scaler.render(output, panel, &mut |c| painted(self, c));
            times.push(cpu() - t);
            let Some((began, k, told)) = self.cabinet.tv.grow.as_ref().map(|g| (g.began.is_some(), g.at(now), g.told)) else { break };
            if waited_ms.is_none() && began {
                waited_ms = Some(asked.elapsed().as_secs_f64() * 1000.0);
            }
            if let Some(d) = dir.filter(|_| k >= shots as f32 * 0.25 && began) {
                painted(self, &mut Canvas::new(buf, w, h));
                super::write_png(buf, w, h, &d.join(format!("grow-{system}-{shots}.png")).to_string_lossy());
                shots += 1;
            }
            if told {
                break;
            }
        }
        let grow_ms = asked.elapsed().as_secs_f64() * 1000.0;
        let state = self.cabinet.tv.grow.as_ref().map(|g| g.state.clone()).unwrap_or_default();
        times.sort_by(f64::total_cmp);
        let at = |q: f64| times.get(((times.len() as f64 - 1.0).max(0.0) * q).round() as usize).copied().unwrap_or(0.0);
        println!(
            "bench-showcase-hand system={system} picture_after_ms={:.0} grown_after_ms={grow_ms:.0} frames={} paint_p50_ms={:.1} paint_p95_ms={:.1} paint_max_ms={:.1} state_bytes={}",
            waited_ms.unwrap_or(-1.0),
            times.len(),
            at(0.5),
            at(0.95),
            at(1.0),
            std::fs::metadata(&state).map_or(0, |m| m.len())
        );
        // pocket-core goes on from the state, as `launch_prepared` starts it (no hold: the picture has grown).
        let Some(d) = dir else { return };
        let log = std::fs::File::create(d.join(format!("pocket-core-{system}.log")));
        let mut cmd = std::process::Command::new(super::host_bin());
        cmd.arg(pocket_ui::store::core_path(&core)).arg(&rom).arg("--system").arg(&system);
        cmd.env(pocket_ui::showcase::STATE_ENV, &state).env(pocket_ui::showcase::FADE_IN_ENV, "500");
        cmd.env(pocket_ui::startup::LAUNCHED_AT, format!("{:.1}", pocket_ui::startup::clock_ms()));
        if let Ok(l) = log {
            cmd.stdout(l);
        }
        let started = Instant::now();
        match cmd.spawn() {
            Ok(mut child) => {
                std::thread::sleep(std::time::Duration::from_secs(4));
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                let _ = child.wait();
                println!("bench-showcase-hand pocket-core ran {:.1} s (its log: pocket-core-{system}.log)", started.elapsed().as_secs_f64());
            }
            Err(e) => println!("bench-showcase-hand pocket-core: {e}"),
        }
    }
}

/// CPU time a process has used (user + system), from /proc/<pid>/stat, in ms.
fn proc_cpu_ms(pid: u32) -> Option<f64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 2..];
    let f: Vec<&str> = rest.split_whitespace().collect();
    let ticks = f.get(11)?.parse::<f64>().ok()? + f.get(12)?.parse::<f64>().ok()?;
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    Some(ticks * 1000.0 / hz.max(1.0))
}

impl App {
    /// `--snapshot bench-showcase:<system>:<row>[:<seconds>[:<dir>]]`: the Cabinet with that system's game at `row`
    /// selected, the TV playing it as on the device (a real `pocket-core --showcase`), painted whenever a new screen is
    /// there, at the panel's size (the scaled layout's downscale included). Prints the paint time per frame (thread CPU),
    /// both processes' CPU and the run's own line; with `<dir>`, a screen every 2 s as PNG there (a contact sheet).
    pub(crate) fn bench_showcase(&mut self, rest: &str, w: u32, h: u32) {
        let mut parts = rest.split(':');
        let system = parts.next().unwrap_or("gb").to_string();
        let row = parts.next().unwrap_or("0").to_string();
        let seconds: f64 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(20.0);
        let dir = parts.next().filter(|d| !d.is_empty()).map(PathBuf::from);
        self.shelf_snapshot(&format!("{system}:cabinet:games:{row}"));
        self.cabinet.inline = false;
        self.pictures.sync = true;
        pocket_ui::status_corner::start(|| {});
        self.text.prewarm();
        self.text.finish_prewarm();
        let panel = super::snapshot_panel_dims();
        let mut buf = vec![0u32; (w * h) as usize];
        let mut output = vec![0u32; (panel.0 * panel.1) as usize];
        let mut scaler = pocket_ui::scaled_layout::ScaledFrame::default();
        scaler.retain = true;
        let full_only = std::env::var_os("POCKETUI_SHOWCASE_FULL").is_some();
        let mut check = pocket_ui::scaled_layout::ScaledFrame::default();
        let mut check_out = vec![0u32; (panel.0 * panel.1) as usize];
        let (mut partials, mut checked, mut differing, mut worst_diff) = (0u32, 0u32, 0usize, 0u32);
        let cpu = || pocket_ui::run_ahead::thread_cpu_ms() * 1000.0;
        // A frame of the TV alone over the last whole one, as the device paints when only the TV asked; every 30th is
        // checked against a whole frame painted afresh (the pixels that differ).
        let mut partial = |app: &mut App, scaler: &mut pocket_ui::scaled_layout::ScaledFrame, output: &mut Vec<u32>, verify: bool| -> Option<f64> {
            let t = cpu();
            if !scaler.render_partial(output, panel, &mut |p, lw, lh| app.paint_tv_partial(&mut Canvas::new(p, lw, lh))) {
                return None;
            }
            let took = cpu() - t;
            if verify {
                check.render(&mut check_out, panel, &mut |c| {
                    app.paint_in_appearance(c, &mut |app, c| {
                        app.paint(c);
                        app.motion_after_paint(c);
                        app.sys.paint(c, &mut app.text, app.menu.is_none());
                        app.paint_leave(c);
                    })
                });
                let mut n = 0;
                for (a, b) in output.iter().zip(&check_out) {
                    let d = [16u32, 8, 0].iter().map(|s| ((a >> s & 0xff) as i32 - (b >> s & 0xff) as i32).unsigned_abs()).max().unwrap_or(0);
                    if d > 2 {
                        n += 1;
                        worst_diff = worst_diff.max(d);
                    }
                }
                checked += 1;
                differing += n;
            }
            partials += 1;
            Some(took)
        };
        let frame = |app: &mut App, scaler: &mut pocket_ui::scaled_layout::ScaledFrame, buf: &mut Vec<u32>, output: &mut Vec<u32>| -> f64 {
            let t = cpu();
            let paint = |app: &mut App, c: &mut Canvas| {
                app.motion_frame_begin(Instant::now());
                app.paint_in_appearance(c, &mut |app, c| {
                    app.paint(c);
                    app.motion_after_paint(c);
                    app.sys.paint(c, &mut app.text, app.menu.is_none());
                    app.paint_leave(c);
                });
            };
            scaler.render(output, panel, &mut |c| paint(app, c));
            // The logical picture too, for the PNGs (not timed).
            let took = cpu() - t;
            if dir.is_some() {
                paint(app, &mut Canvas::new(buf, w, h));
            }
            took
        };
        // The rest on the game: the still picture comes from its thread, the TV turns on after DWELL.
        let begun = Instant::now();
        while self.cabinet.tv.live.as_ref().is_none_or(|l| l.pic.is_none()) && begun.elapsed() < std::time::Duration::from_secs(12) {
            self.cabinet.tv.poll();
            frame(self, &mut scaler, &mut buf, &mut output);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let Some(pid) = self.cabinet.tv.live.as_ref().map(|l| l.child.id()) else {
            let item = self.items.get(self.sel).map(|i| format!("{i:?}")).unwrap_or_default();
            println!("bench-showcase none: the TV did not start ({item}; plays={:?})", self.cabinet.tv.plays.as_ref().map(|(w, p)| (w.rom.display().to_string(), *p)));
            return;
        };
        let to_live = begun.elapsed();
        let rom = self.cabinet.tv.live.as_ref().map(|l| l.want.rom.display().to_string()).unwrap_or_default();
        let (ui0, core0) = (proc_cpu_ms(std::process::id()).unwrap_or(0.0), proc_cpu_ms(pid).unwrap_or(0.0));
        let t0 = Instant::now();
        let mut us = Vec::new();
        let mut next_shot = 0.0f64;
        let mut shots = 0;
        while t0.elapsed().as_secs_f64() < seconds && self.cabinet.tv.live.is_some() {
            let fresh = self.cabinet.tv.live.as_mut().is_some_and(|l| l.reader.fresh());
            if !fresh {
                std::thread::sleep(std::time::Duration::from_millis(2));
                continue;
            }
            let verify = us.len() % 30 == 29;
            let took = if full_only { None } else { partial(self, &mut scaler, &mut output, verify) };
            us.push(match took {
                Some(t) => t,
                None => frame(self, &mut scaler, &mut buf, &mut output),
            });
            if dir.is_some() && t0.elapsed().as_secs_f64() >= next_shot && took.is_some() {
                // The PNG shows the logical frame: paint it whole (not timed).
                frame(self, &mut scaler, &mut buf, &mut output);
            }
            if let Some(d) = &dir {
                if t0.elapsed().as_secs_f64() >= next_shot {
                    if let Err(e) = std::fs::create_dir_all(d) {
                        println!("bench-showcase: {}: {e}", d.display());
                    }
                    super::write_png(&buf, w, h, &d.join(format!("showcase-{system}-{:02}.png", shots)).to_string_lossy());
                    shots += 1;
                    next_shot += 2.0;
                }
            }
        }
        let secs = t0.elapsed().as_secs_f64();
        let (ui1, core1) = (proc_cpu_ms(std::process::id()).unwrap_or(0.0), proc_cpu_ms(pid).unwrap_or(0.0));
        let frames = self.cabinet.tv.live.as_ref().map_or(0, |l| l.frames);
        // POCKETUI_SHOWCASE_HAND=1: then A, as on the device: the run hands over, the picture grows (each frame painted
        // whole and timed, PNGs at its steps into `<dir>`), and pocket-core goes on from the state (its log in `<dir>`).
        if std::env::var_os("POCKETUI_SHOWCASE_HAND").is_some() {
            self.bench_hand(w, h, &mut scaler, &mut buf, &mut output, dir.as_deref());
            return;
        }
        self.cabinet.tv.showcase_stop();
        let end = Instant::now();
        while !self.cabinet.tv.reap.is_empty() && end.elapsed() < std::time::Duration::from_secs(3) {
            self.cabinet.tv.reap(Instant::now());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        us.sort_by(f64::total_cmp);
        let at = |q: f64| us.get(((us.len() as f64 - 1.0).max(0.0) * q).round() as usize).copied().unwrap_or(0.0);
        let core_line = std::fs::read_to_string(std::env::temp_dir().join("pocket-showcase.log"))
            .ok()
            .and_then(|l| l.lines().rev().find(|l| l.starts_with("showcase-core")).map(str::to_string))
            .unwrap_or_default();
        println!(
            "bench-showcase system={system} rom={rom} panel={}x{} logical={w}x{h} to_live_ms={:.0} secs={secs:.1} painted={} painted_per_s={:.1} tv_frames={frames} paint_p50_us={:.0} paint_p95_us={:.0} paint_max_us={:.0} ui_cpu_pct={:.1} core_cpu_pct={:.1}",
            panel.0,
            panel.1,
            to_live.as_secs_f64() * 1000.0,
            us.len(),
            us.len() as f64 / secs.max(0.001),
            at(0.5),
            at(0.95),
            at(1.0),
            (ui1 - ui0) / (secs * 10.0),
            (core1 - core0) / (secs * 10.0),
        );
        println!("bench-showcase-partial mode={} partial_frames={partials} checked={checked} differing_px_total={differing} worst_channel_diff={worst_diff}", if full_only { "full" } else { "partial" });
        println!("{core_line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_snap(dir: &Path, want: &Want, rgb: [u8; 3]) {
        let file = pocket_ui::game_pictures::path(dir, pocket_ui::game_pictures::Kind::Snap, &want.system, &want.rom);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut encoder = png::Encoder::new(std::fs::File::create(file).unwrap(), 4, 4);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&rgb.repeat(16)).unwrap();
    }

    /// Settings → Look → Cozy extras → TV plays the game, off at the start: a game resting on the glass long enough
    /// to play starts no player while it is off (red before the switch: the showcase was on for everyone), and does
    /// with it on.
    /// The grow is over once grown: from then on the shelf kept for it must not be painted over the game's pause menu
    /// (crash sweep, 14.11.2026: after A on the playing TV, HOME paused the game but the kept shelf and grow stayed
    /// on screen for the whole game; red before: nothing ended the grow while `launch_at` was set).
    #[test]
    fn a_grow_is_over_once_it_has_grown() {
        let t0 = Instant::now();
        let long = std::time::Duration::from_millis(360);
        let mut g = Grow {
            rom: PathBuf::from("Game.gb"),
            state: PathBuf::new(),
            origin: origin(),
            from: (0, 0, 10, 10),
            tv: Rc::new(Pic::new(2, 2, 0)),
            rx: None,
            game: None,
            asked: t0,
            began: None,
            long,
            told: true,
            kept: None,
        };
        assert!(!g.over(t0 + std::time::Duration::from_secs(60)), "not begun (waiting for the picture): not over");
        g.began = Some(t0);
        assert!(!g.over(t0 + long), "the last frames are still to come");
        assert!(g.over(t0 + long + std::time::Duration::from_millis(40)), "over");
        assert!(g.over(t0 + std::time::Duration::from_secs(60)), "over for the whole game");
        assert!(!g.poll(t0 + std::time::Duration::from_secs(60)), "no more frames wanted");
    }

    #[test]
    fn the_tv_starts_no_player_unless_tv_plays_the_game_is_on() {
        let dir = tempfile::tempdir().unwrap();
        let cores = dir.path().join("cores");
        std::fs::create_dir_all(&cores).unwrap();
        std::fs::write(cores.join("gambatte_libretro.so"), b"x").unwrap();
        std::env::set_var("POCKETUI_CORES", &cores);
        let want = Want { system: "gb".into(), rom: dir.path().join("Never Played.gb"), cover: None, w: 90, h: 70, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        assert!(pocket_ui::showcase::core_for("gb", &want.rom).is_some(), "the test has a core to start");
        let rested = Instant::now();
        let later = rested + pocket_ui::showcase::DWELL + std::time::Duration::from_millis(100);
        // A game that was never played, rested on past the rest, able to play.
        let fresh = || {
            let mut tv = TvState::default();
            tv.rest = Some((want.clone(), rested));
            tv.plays = Some((want.clone(), true));
            tv
        };
        let mut off = fresh();
        showcase_step_with(&mut off, &want, dir.path(), later, false);
        assert!(off.starting.is_none() && off.live.is_none() && off.orphans.is_empty(), "off: no player was started");
        assert!(pocket_ui::cozy_extras::Extras::default().get(pocket_ui::cozy_extras::Extra::TvPlaysGame) == false, "off at the start");
        let mut on = fresh();
        showcase_step_with(&mut on, &want, dir.path(), later, true);
        assert!(on.starting.is_some(), "on: the player is being started");
        on.showcase_stop();
    }

    /// A handheld game whose handheld the lower desk shows hides the TV (`paint_cabinet_tv`): a run that was starting on
    /// the glass for the game before (a SNES game's TV, then a DS game) is stopped, not left playing unseen; the glass
    /// keeps neither its picture nor its rest, so the next game on a TV rests anew and never shows the old picture.
    #[test]
    fn hiding_the_tv_stops_its_run_and_forgets_the_glass() {
        let dir = tempfile::tempdir().unwrap();
        let want = Want { system: "snes".into(), rom: dir.path().join("Game.sfc"), cover: None, w: 90, h: 70, lcd: false, console_fallback: false, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        let glass = |tv: &mut TvState| {
            tv.rest = Some((want.clone(), Instant::now()));
            tv.plays = Some((want.clone(), true));
            tv.shown = Some((want.clone(), Some(Rc::new(Pic::new(90, 70, 0xff0000)))));
            tv.played = Some(want.clone());
            tv.dwell_asked = true;
        };
        // A run on its way (pocket-core being copied off the frame): it is stopped as it arrives.
        let mut tv = TvState::default();
        glass(&mut tv);
        let (_tx, rx) = std::sync::mpsc::channel();
        tv.starting = Some((want.clone(), dir.path().join("starting.frames"), rx));
        tv.hide();
        assert!(tv.starting.is_none(), "the run on its way is no longer awaited for the glass");
        assert_eq!(tv.orphans.len(), 1, "it is stopped as it arrives");
        // A run playing on the glass: ended at once.
        let mut tv = TvState::default();
        glass(&mut tv);
        let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let file = dir.path().join("live.frames");
        tv.live = Some(Live { want: want.clone(), child, core: PathBuf::new(), origin: None, reader: pocket_ui::showcase::Reader::new(&file), file, started: Instant::now(), pic: None, frames: 0 });
        tv.handheld = true;
        tv.hide();
        assert!(tv.live.is_none() && !tv.is_live(), "no run goes on behind the hidden TV");
        let (mut child, _) = tv.reap.pop().expect("the stopped run is reaped");
        let begun = Instant::now();
        while child.try_wait().unwrap().is_none() && begun.elapsed() < std::time::Duration::from_secs(2) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(child.try_wait().unwrap().is_some(), "the run was told to end");
        assert!(tv.rest.is_none() && tv.played.is_none() && !tv.dwell_asked, "the glass rests on nothing: the next game rests anew");
        assert!(tv.shown.is_none() && tv.prev.is_none() && tv.frame.is_none() && tv.body.is_none(), "no old picture comes back on the next TV");
        assert!(!tv.handheld, "nothing stands there");
    }

    /// From one console's shelf to the next the desk shows the next one's TV at once, and its picture some frames later
    /// (the worker's): until then the glass is dark, never the last console's game stretched onto it or fading out on it.
    /// Along one console's shelf the last picture stays until the next one fades in.
    #[test]
    fn the_last_consoles_game_never_shows_on_the_next_consoles_tv() {
        const RED: u32 = 0xff0000;
        let dir = tempfile::tempdir().unwrap();
        let want = |system: &str, name: &str| Want { system: system.into(), rom: dir.path().join(name), cover: None, w: 90, h: 70, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        let shows = |w: &Want| {
            let now = Instant::now();
            let mut tv = TvState::default();
            tv.shown = Some((want("snes", "First.sfc"), Some(Rc::new(Pic::new(90, 70, RED)))));
            // Another one still fading out under it.
            tv.prev = Some(Some(Rc::new(Pic::new(90, 70, RED))));
            tv.since = Some(now);
            tv.select(w.clone(), dir.path(), false, now);
            (tv.shown.as_ref().map(|(w, _)| w.system.clone()), tv.prev.is_some())
        };
        assert_eq!(shows(&want("psx", "Second.chd")), (None, false), "another console: nothing of the last one's");
        let lcd = Want { lcd: true, ..want("snes", "Second.sfc") };
        assert_eq!(shows(&lcd), (None, false), "a flat screen after a tube");
        assert_eq!(shows(&want("snes", "Second.sfc")), (Some("snes".to_string()), true), "the same shelf: the picture stays for the crossfade");
    }

    #[test]
    fn switching_consoles_mid_showcase_never_flashes_the_old_live_frame() {
        const STILL_RED: u32 = 0xff0000;
        const LIVE_GREEN: u32 = 0x00ff00;
        let dir = tempfile::tempdir().unwrap();
        let body = cabinet_tv::body_for(cabinet_tv::TvModel::Wood80s, 2.0);
        let (gw, gh) = (body.glass.2, body.glass.3);
        assert!(gw > 0 && gh > 0);
        let want = |system: &str, name: &str, lcd: bool| Want {
            system: system.into(),
            rom: dir.path().join(name),
            cover: None,
            w: gw,
            h: gh,
            lcd,
            console_fallback: true,
            quad: None,
            played: pocket_ui::look_settings::TvPlayed::Saved,
        };
        fn glass_matches(body: &Body, composed: &Pic, expected: impl Fn(usize, usize) -> u32) {
            let (gx, gy, gw, gh) = body.glass;
            let mut checked = 0usize;
            for y in 0..gh as usize {
                for x in 0..gw as usize {
                    if body.mask[y * gw as usize + x] {
                        let idx = (gy as usize + y) * body.pic.w as usize + (gx as usize + x);
                        assert_eq!(composed.px[idx], expected(x, y), "unexpected glass pixel at ({x}, {y})");
                        checked += 1;
                    }
                }
            }
            assert!(checked > 0, "the TV glass must contain masked pixels");
        }
        let run_case = |with_still: bool, next: Want| {
            let now = Instant::now();
            let mut tv = TvState::default();
            let old = want("snes", "First.sfc", false);
            tv.rest = Some((old.clone(), now));
            if with_still {
                tv.shown = Some((old.clone(), Some(Rc::new(Pic::new(gw, gh, STILL_RED)))));
            }
            let child = std::process::Command::new("sleep").arg("30").spawn().unwrap();
            let file = dir.path().join("live.frames");
            tv.live = Some(Live {
                want: old,
                child,
                core: PathBuf::new(),
                origin: None,
                reader: pocket_ui::showcase::Reader::new(&file),
                file,
                started: now,
                pic: Some(Rc::new(Pic::new(gw, gh, LIVE_GREEN))),
                frames: 1,
            });
            tv.select(next, dir.path(), false, now);
            let reap = tv.reap.pop();
            if let Some((mut child, _)) = reap {
                let begun = Instant::now();
                while child.try_wait().unwrap().is_none() && begun.elapsed() < std::time::Duration::from_secs(2) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(child.try_wait().unwrap().is_some(), "the stopped showcase run exited");
            }
            tv
        };

        // Cross-console switch (SNES -> Mega Drive, shared TV body): the first composed frame shows only the bare glass.
        for with_still in [true, false] {
            let mut tv = run_case(with_still, want("megadrive", "Second.md", false));
            assert!(tv.live.is_none() && tv.shown.is_none() && tv.prev.is_none() && tv.since.is_none(), "with_still={with_still}: old layers and fade cleared");
            let composed = tv.compose(&body, Instant::now());
            glass_matches(&body, &composed, |x, y| {
                let (gx, gy, _, _) = body.glass;
                body.pic.px[(gy as usize + y) * body.pic.w as usize + (gx as usize + x)]
            });
        }

        // Display change on the same system (CRT -> LCD): no old frame lingers either.
        let mut tv = run_case(true, want("snes", "First.sfc", true));
        assert!(tv.live.is_none() && tv.shown.is_none() && tv.prev.is_none() && tv.since.is_none(), "display change clears old layers and fade");
        let composed = tv.compose(&body, Instant::now());
        glass_matches(&body, &composed, |x, y| {
            let (gx, gy, _, _) = body.glass;
            body.pic.px[(gy as usize + y) * body.pic.w as usize + (gx as usize + x)]
        });

        // Same console and display: the showcase hands its last frame to the crossfade as before.
        let mut tv = run_case(true, want("snes", "Second.sfc", false));
        assert!(tv.live.is_none(), "same console stops the old run");
        assert_eq!(tv.shown.as_ref().map(|(w, _)| w.system.as_str()), Some("snes"));
        let fade_start = tv.since.expect("same console starts a crossfade");
        assert!(tv.prev.is_some(), "same console keeps the live frame for the crossfade");
        let composed = tv.compose(&body, fade_start);
        glass_matches(&body, &composed, |_, _| 0xff00_0000 | LIVE_GREEN);
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_replacing_a_picture_at_the_same_path_refreshes_the_selected_tv() {
        let dir = tempfile::tempdir().unwrap();
        let want = Want { system: "snes".into(), rom: PathBuf::from("Game.sfc"), cover: None, w: 90, h: 70, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        write_snap(dir.path(), &want, [230, 10, 10]);
        let mut tv = TvState::default();
        tv.select(want.clone(), dir.path(), true, Instant::now());
        let old = tv.shown.as_ref().unwrap().1.clone().unwrap();
        let center = 35 * 90 + 45;
        assert!((old.px[center] >> 16 & 0xff) > (old.px[center] & 0xff) * 3);

        // The initial inline selection can still have its original worker reply queued. Its generation must not
        // refill the decoded cache; replacing the file wins without changing Want or starting a second worker.
        write_snap(dir.path(), &want, [10, 10, 230]);
        tv.pictures_changed();
        assert!(Rc::ptr_eq(&old, tv.shown.as_ref().unwrap().1.as_ref().unwrap()), "keep the old screen while loading");
        let started = Instant::now();
        while tv.refresh && started.elapsed() < crate::test_clock::timeout(std::time::Duration::from_secs(3)) {
            tv.select(want.clone(), dir.path(), false, Instant::now());
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!tv.refresh, "the real loader delivered the replacement");
        let new = tv.shown.as_ref().unwrap().1.as_ref().unwrap();
        assert!(!Rc::ptr_eq(&old, new));
        assert!((new.px[center] & 0xff) > (new.px[center] >> 16 & 0xff) * 3, "the same path now shows the new blue picture");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_hidden_tv_finishes_waiting_and_has_its_picture_when_the_cabinet_returns() {
        let dir = tempfile::tempdir().unwrap();
        let want = Want { system: "snes".into(), rom: PathBuf::from("Game.sfc"), cover: None, w: 90, h: 70, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        write_snap(dir.path(), &want, [20, 210, 20]);
        let mut tv = TvState::default();
        tv.select(want.clone(), dir.path(), false, Instant::now());
        assert!(tv.busy(Instant::now()));
        assert!(tv.shown.is_none(), "the initial frame asked the real worker");

        // Settings, a card or another look is painted now. Only the common event-loop poll runs; there is no
        // paint_cabinet_tv/select call to consume the answer. Finishing must stop the redraw timer anyway.
        let started = Instant::now();
        let mut repaint = false;
        while tv.busy(Instant::now()) && started.elapsed() < crate::test_clock::timeout(std::time::Duration::from_secs(3)) {
            repaint |= tv.poll();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(repaint, "the completed picture requests one frame");
        assert!(!tv.busy(Instant::now()), "a hidden TV no longer keeps the UI animating");
        assert!(tv.shown.is_none(), "the hidden Cabinet has not painted");

        // Returning to the Cabinet uses the already completed result on its first frame, without another wait.
        tv.select(want, dir.path(), false, Instant::now());
        assert!(tv.shown.as_ref().unwrap().1.is_some());
        assert!(!tv.busy(Instant::now()));
    }

    #[test]
    fn box_art_found_while_resting_on_a_game_does_not_restart_its_showcase() {
        // 13.11.2026 on the H700: the cover arrived 18 s into the run, the game's Want changed with it, and the TV
        // started the game over after another rest.
        let dir = tempfile::tempdir().unwrap();
        let want = Want { system: "snes".into(), rom: PathBuf::from("Game.sfc"), cover: None, w: 90, h: 70, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        let mut tv = TvState::default();
        let t0 = Instant::now();
        tv.select(want.clone(), dir.path(), true, t0);
        tv.played = Some(want.clone());
        let with_cover = Want { cover: Some(dir.path().join("cover.png")), ..want.clone() };
        tv.select(with_cover.clone(), dir.path(), true, t0 + std::time::Duration::from_secs(1));
        assert_eq!(tv.rest.as_ref().unwrap().1, t0, "the same game keeps its rest");
        assert!(tv.played.as_ref().is_some_and(|p| same_game(p, &with_cover)), "and a run that ended stays ended");
        let later = t0 + std::time::Duration::from_secs(2);
        tv.select(Want { rom: PathBuf::from("Other.sfc"), ..want }, dir.path(), true, later);
        assert_eq!(tv.rest.as_ref().unwrap().1, later, "another game rests anew");
        assert!(tv.played.is_none());
    }

    /// Of a run with a game that nobody has played yet.
    fn origin() -> pocket_ui::showcase::Origin {
        let dir = tempfile::tempdir().unwrap();
        let [rom, core] = ["Game.gb", "core.so"].map(|name| dir.path().join(name));
        for file in [&rom, &core] {
            std::fs::write(file, b"x").unwrap();
        }
        pocket_ui::showcase::Origin::of(dir.path(), &dir.path().join("run"), "gb", &rom, &core).unwrap()
    }

    fn grow(rx: Receiver<Option<(pocket_ui::image::Image, pocket_ui::launch_picture::Prepared)>>, asked: Instant, long: std::time::Duration) -> Grow {
        Grow { rom: PathBuf::from("Game.gb"), state: PathBuf::new(), origin: origin(), from: (1000, 100, 120, 90), tv: Rc::new(Pic::new(120, 90, 0)), rx: Some(rx), game: None, asked, began: None, long, told: false, kept: None }
    }

    #[test]
    fn a_on_the_playing_tv_grows_its_picture_to_where_the_game_draws() {
        let t0 = Instant::now();
        let ms = std::time::Duration::from_millis;
        let (tx, rx) = std::sync::mpsc::channel();
        let mut g = grow(rx, t0, pocket_ui::showcase::GROW);
        assert!(g.poll(t0));
        assert_eq!(g.rect(g.at(t0)), g.from, "until the game's picture is there the TV's stays on the glass");
        let img = pocket_ui::image::Image { w: 160, h: 144, px: vec![0x336699; 160 * 144] };
        let scaled = pocket_ui::launch_picture::scaled(&img, 1067, 960);
        tx.send(Some((img, pocket_ui::launch_picture::Prepared { rom: PathBuf::from("Game.gb"), x: 107, y: 0, img: scaled }))).unwrap();
        let t1 = t0 + ms(30);
        assert!(g.poll(t1));
        assert_eq!(g.rect(g.at(t1)), g.from, "it starts on the glass: no jump at A");
        let half = g.rect(g.at(t1 + pocket_ui::showcase::GROW / 2));
        assert!(half.2 > 120 && half.2 < 1067 && half.0 < 1000 && half.0 > 107, "half grown: {half:?}");
        assert_eq!(g.rect(g.at(t1 + pocket_ui::showcase::GROW)), (107, 0, 1067, 960), "it ends where pocket-core draws the game's frame");
        assert!(!g.told, "not grown yet: pocket-core still holds the game");
        assert!(!g.poll(t1 + pocket_ui::showcase::GROW + ms(50)), "grown: no more frames for it");
        assert!(g.told, "grown: pocket-core is told, painted or not");
    }

    #[test]
    fn without_the_games_picture_the_tv_picture_stays_on_the_glass() {
        // The run ended before it could hand over: the shelf goes dark around the TV's last picture, and the game
        // starts (pocket-core finds no state) without anything jumping.
        let t0 = Instant::now();
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut g = grow(rx, t0, pocket_ui::showcase::GROW);
        assert!(g.poll(t0 + HAND_WAIT / 2) && g.began.is_none(), "it waits a moment for the picture");
        g.poll(t0 + HAND_WAIT);
        assert!(g.began.is_some(), "then it goes on without");
        assert_eq!(g.rect(g.at(t0 + HAND_WAIT + pocket_ui::showcase::GROW)), g.from);
        // Motion off: no growing, the game's place at once.
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut still = grow(rx, t0, std::time::Duration::ZERO);
        drop(_tx);
        still.poll(t0);
        assert_eq!(still.at(t0), 1.0);
    }

    #[test]
    fn the_tv_fits_every_screen_or_is_left_out() {
        // The Mini V2, 1280 x 720, 640 x 480 (laid out at 1280 x 960, `scaled_layout`) with a roomy and with a tight
        // showcase.
        for (w, h, room) in [(1240, 1080, 420), (1280, 720, 260), (1280, 960, 300), (1280, 960, 60)] {
            match tv_scale(w, h, room) {
                Some(f) => {
                    let t = cabinet_tv::template();
                    let (tw, th) = (t.body.w as f32 * f, t.body.h as f32 * f);
                    // A dense screen's TV (`DENSE_H`) may take up to `DENSE_WIDE` of the width, the others a quarter.
                    let wide = if h >= DENSE_H { DENSE_WIDE } else { 0.25 };
                    assert!(th <= room as f32 && tw <= w as f32 * wide + 0.5, "{w}x{h} room {room}: {tw}x{th}");
                    assert!(t.glass.3 as f32 * f >= 60.0);
                }
                None => assert!(room < 120, "{w}x{h} room {room}: a TV was expected"),
            }
        }
        assert!(tv_scale(1240, 1080, 420).is_some_and(|f| (f * 2.0).fract() == 0.0), "whole or half template pixels on the Mini V2");
    }

    #[test]
    fn on_dense_1080_line_screens_the_tv_is_bigger_in_whole_or_half_template_pixels() {
        // 30.11.2026 on the RG556 (1920 x 1080 on 5.5"): rounded down, the TV was 213 lines, a centimetre of glass.
        let t = cabinet_tv::template();
        pocket_ui::scaled_layout::set_step((1920, 1080), (1920, 1080));
        for (w, room) in [(1920, 370), (1240, 420)] {
            let f = tv_scale(w, 1080, room).expect("a TV");
            assert!(f >= 4.0 && (f * 2.0).fract() == 0.0, "{w}x1080: {f}");
            if w == 1920 {
                // 4 too small, 5 too big.
                assert_eq!(f, 4.5, "between 4 and 5 on the RG556");
            }
            assert!(t.body.h as f32 * f <= (room - 12) as f32 && t.body.w as f32 * f <= w as f32 * DENSE_WIDE, "{w}x1080: {f}");
        }
        // The Smart Pro's 720 lines keep theirs.
        pocket_ui::scaled_layout::set_step((1280, 720), (1280, 720));
        assert_eq!(tv_scale(1280, 720, 260), Some(2.0));
    }

    #[test]
    fn only_a_square_canvas_gets_the_square_tv() {
        // The RG Rotate's and the RG CubeXX's 720x720, laid out at 1440x1440: the TV seven template pixels, a handheld in
        // its place six (`SQUARE_TV`, `SQUARE_HAND`); never more than its showcase holds.
        let t = cabinet_tv::template();
        assert_eq!(square_scale(1440, 1440, 520, 508, SQUARE_TV), Some(7.0), "the TV on the square");
        assert_eq!(square_scale(1440, 1440, 520, 508, SQUARE_HAND), Some(6.0), "a handheld in its place");
        assert!(square_scale(1440, 1440, 300, 508, SQUARE_TV).is_some_and(|f| t.body.h as f32 * f <= 288.0), "a short showcase");
        assert!(square_scale(1440, 1440, 700, 400, SQUARE_TV).is_some_and(|f| t.body.h as f32 * f <= 400.0), "never over the scene's top");
        for (w, h) in [(640, 480), (1280, 960), (1024, 768), (1240, 1080), (1280, 720), (1920, 1080), (1440, 1080)] {
            assert_eq!(square_scale(w, h, 520, 508, SQUARE_TV), None, "{w}x{h} keeps its rule");
        }
    }

    #[test]
    fn on_640x480_the_tv_stands_as_tall_as_the_case() {
        // Step 2 of the showcase on the H700: at 2 template pixels a pixel of the 1280 x 960 layout the TV was 71 screen
        // lines of 480, its game hard to make out; one step more and it is as tall as the case out of the shelf.
        let t = cabinet_tv::template();
        pocket_ui::scaled_layout::set_step((1280, 960), (1280, 960));
        assert_eq!(tv_scale(1280, 960, 300), Some(2.0), "a 1280 x 960 screen keeps its size");
        pocket_ui::scaled_layout::set_step((1280, 960), (640, 480));
        let f = tv_scale(1280, 960, 300).expect("a TV on 640 x 480");
        assert_eq!(f, 3.0);
        assert!(t.body.h as f32 * f <= 300.0 - 12.0 && t.body.w as f32 * f <= 320.0, "still in the showcase, a quarter of the width at most");
        // A tall case out (little room): it shrinks to fit, as before.
        assert!(tv_scale(1280, 960, 180).is_some_and(|f| t.body.h as f32 * f <= 180.0));
        pocket_ui::scaled_layout::set_step((1280, 960), (1280, 960));
    }

    /// The TV's share of the height on every screen pocket-ui is judged on, laid out as the live frame lays it out, in a
    /// showcase with room: 960 x 720 has the page of 640 x 480 and the same TV on it; the others keep theirs.
    #[test]
    fn on_every_screen_the_tv_has_its_share_of_the_height() {
        let t = cabinet_tv::template();
        let share = |panel: (u32, u32), room: i32| {
            let page = pocket_ui::scaled_layout::logical_size_for(panel, false);
            let f = pocket_ui::scaled_layout::with_step(page, panel, || tv_scale(page.0 as i32, page.1 as i32, room)).expect("a TV");
            assert!(t.body.h as f32 * f <= room as f32 - 12.0, "{panel:?}: inside the showcase");
            (page, t.body.h as f32 * f / page.1 as f32)
        };
        let (page, small) = share((640, 480), 300);
        assert_eq!(page, (1280, 960));
        assert_eq!(share((960, 720), 300), (page, small), "960 x 720 as 640 x 480");
        for (panel, room, least, most) in [
            ((640, 480), 300, 0.215, 0.23),
            ((960, 720), 300, 0.215, 0.23),
            ((720, 720), 460, 0.215, 0.225),
            ((1024, 768), 250, 0.225, 0.235),
            ((1280, 720), 260, 0.19, 0.205),
            ((1920, 1080), 370, 0.29, 0.30),
            ((2560, 1600), 600, 0.325, 0.34),
        ] {
            let (_, tv) = share(panel, room);
            assert!((least..=most).contains(&tv), "{panel:?}: {tv}");
        }
        // A real 1280 x 960 screen keeps its size: nothing of its page is lost.
        let (_, native) = share((1280, 960), 300);
        assert!(native < small);
    }

    #[test]
    fn tv_with_wake_callback_stays_idle_while_loading_and_wakes_on_completion() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let want = Want { system: "snes".into(), rom: PathBuf::from("Game.sfc"), cover: None, w: 90, h: 70, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::TvPlayed::Saved };
        write_snap(dir.path(), &want, [20, 210, 20]);
        let wakes = std::sync::Arc::new(AtomicUsize::new(0));
        let w2 = wakes.clone();
        let mut tv = TvState {
            wake: Some(std::sync::Arc::new(move || { w2.fetch_add(1, Ordering::Relaxed); })),
            ..TvState::default()
        };
        tv.select(want.clone(), dir.path(), false, Instant::now());
        assert!(!tv.busy(Instant::now()), "background decode must not spin 60 fps when a wake callback is wired");
        let started = Instant::now();
        while wakes.load(Ordering::Relaxed) == 0 && started.elapsed() < std::time::Duration::from_secs(3) {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(wakes.load(Ordering::Relaxed) >= 1, "worker fired the wake callback once the screen finished");
        assert!(tv.poll(), "polling after the wake consumes the decoded screen");
        tv.select(want, dir.path(), false, Instant::now());
        assert!(tv.shown.as_ref().unwrap().1.is_some());
    }

    #[test]
    fn played_game_showcase_follows_tv_played_setting() {
        use pocket_ui::look_settings::TvPlayed;
        assert!(!showcase_allowed_for(true, TvPlayed::Saved), "default Saved keeps played games on their saved spot");
        assert!(showcase_allowed_for(true, TvPlayed::Playing), "Playing allows live showcase on played games too");
        assert!(showcase_allowed_for(false, TvPlayed::Saved), "unplayed games still allow live showcase in Saved mode");
        assert!(showcase_allowed_for(false, TvPlayed::Playing), "unplayed games still allow live showcase in Playing mode");
    }
}

/// `s` stretched to `w` x `h`, nearest: for the few frames until the picture made for this glass is there.
fn stretched(s: &Pic, w: i32, h: i32) -> Pic {
    let mut out = Pic::new(w, h, 0);
    for y in 0..h {
        let sy = (y * s.h / h).min(s.h - 1);
        for x in 0..w {
            out.px[(y * w + x) as usize] = s.px[(sy * s.w + (x * s.w / w).min(s.w - 1)) as usize];
        }
    }
    out
}
