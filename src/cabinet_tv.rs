//! The TV on the cabinet (0.1.4, Cabinet look only): a small 1990s CRT television standing on the cabinet's top board
//! beside the case out of the shelf, showing the selected game: its downloaded screenshot (`game_pictures`, Snap),
//! else the newest picture of the player's own play (the resume state's preview or the frame kept at Quit,
//! `launch_picture::source`), else its cover. The picture gets a light CRT look (a slightly curved glass, scanlines, a
//! darker rim and a warm glow) and crossfades in [`FADE`] when the selection changes (Motion Off: at once). No video.
//!
//! Cost: the TV's body is scaled once per size on the UI thread (a few thousand pixels). Finding the picture, decoding
//! it and the CRT look run on the `cabinet-tv` thread ([`Loader`]); the UI thread only asks and copies a finished
//! screen (`Pic`) in. The last [`KEEP`] screens are kept, so scrolling back is instant. The picture is PixelLab pixel
//! art (`assets/media/tv`, generated from text: Wikimedia Commons has no clean public-domain photo of a 90s portable
//! CRT; prompt and seed in `SOURCES.md` there), its glass painted one flat magenta that marks where the screen goes.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use crate::cabinet_art::Pic;
use crate::system_art::Sprite;
use crate::image::Image;

#[path = "cabinet_tv_art.rs"]
mod art;
pub use art::*;
#[cfg(test)]
use art::GLASS;

/// Which picture the TV shows for a game, respecting the current `Played games on TV` setting (`look_settings::tv_played`):
/// in `Saved` mode (default), the player's newest own picture comes first, then the downloaded screenshot, then the cover;
/// in `Playing` mode, played games use the same gameplay screenshot / cover priority as unplayed games.
pub fn source(data_dir: &Path, system: &str, rom: &Path, cover: Option<&Path>) -> Option<PathBuf> {
    source_for(data_dir, system, rom, cover, crate::look_settings::tv_played())
}

/// [`source`] with an explicit [`crate::look_settings::TvPlayed`] mode.
pub fn source_for(data_dir: &Path, system: &str, rom: &Path, cover: Option<&Path>, played: crate::look_settings::TvPlayed) -> Option<PathBuf> {
    if played == crate::look_settings::TvPlayed::Saved {
        if let Some(p) = own_moment(data_dir, system, rom) {
            return Some(p);
        }
    }
    let snap = crate::game_pictures::path(data_dir, crate::game_pictures::Kind::Snap, system, rom);
    if snap.is_file() {
        return Some(snap);
    }
    cover.filter(|c| c.is_file()).map(Path::to_path_buf)
}

/// What the screen shows for `w`: its picture through the CRT look (a handheld's display: the LCD look), else on the
/// TV its console (a handheld's display stays lit without a picture). Reads the disk.
fn make(dir: &Path, w: &Want) -> Option<Pic> {
    let img = source_for(dir, &w.system, &w.rom, w.cover.as_deref(), w.played).and_then(|p| crate::image::load_image(&p));
    if w.lcd {
        return img.map(|img| lcd_for(&img, w.w, w.h, w.quad));
    }
    match img {
        Some(img) => Some(crt(&img, w.w, w.h)),
        None if w.console_fallback => console_screen(&w.system, w.w, w.h),
        None => None,
    }
}

/// The player's newest own picture of a game: armGBA and DSperate keep their moments apart from the other cores'
/// (`slots::base_for_core`), so the newest of those and the others' is the one the core played last wrote, the one
/// Continue goes back to (the empty core alone missed armGBA's). Known limit: after switching
/// the core without playing, this is still the last played core's moment until the new core writes one.
fn own_moment(data_dir: &Path, system: &str, rom: &Path) -> Option<PathBuf> {
    let own = crate::region_pairs::own_system(system, rom);
    let special = if own == "nds" { Some("dsperate") } else if crate::armgba::is_system(own) { Some(crate::armgba::CORE) } else { None };
    let bases: Vec<PathBuf> = std::iter::once("").chain(special).map(|core| crate::slots::base_for_core_at(own, rom, core)).collect();
    own_moment_in(&bases, &crate::lastframe::frame_path(data_dir, system, rom))
}

/// [`own_moment`] over the given moment bases and the frame kept at Quit: the newest picture of them.
fn own_moment_in(bases: &[PathBuf], kept: &Path) -> Option<PathBuf> {
    bases
        .iter()
        .filter_map(|base| match crate::launch_picture::source_at(base, kept)? {
            crate::launch_picture::Source::Resume(p) | crate::launch_picture::Source::Kept(p) => Some(p),
        })
        .max_by_key(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
}

/// A handheld's display picture: laid into its tilted glass (`lcd_in` for one screen, `lcd_in_two` for dual-screen
/// handhelds like the DS and 3DS), else straight.
pub fn lcd_for(img: &Image, w: i32, h: i32, quad: Option<ScreenQuads>) -> Pic {
    match quad {
        Some(ScreenQuads::One(q)) => lcd_in(img, w, h, q),
        Some(ScreenQuads::Two(qs)) => lcd_in_two(img, w, h, qs),
        None => lcd(img, w, h),
    }
}

/// The handheld a game is shown on instead of the TV (hand test idea, 16.11.2026: a Game Boy game on a Game Boy, a PSP
/// game on a PSP, the game on its little display): the plain picture and display of the handheld its start shows
/// (`insert_scene::scene_system`, `plain_display`: the Game Boy for the Mega Duck, the GBA SP when that is the chosen
/// GBA). None for a game played on a TV, and for what is not a game.
pub fn handheld(system: &str) -> Option<(&'static Sprite, &'static crate::insert_scene::PlainDisplay)> {
    if system.is_empty() {
        return None;
    }
    let shown = crate::insert_scene::scene_system(system);
    Some((crate::system_art::get(shown)?, crate::insert_scene::plain_display(shown)?))
}

/// What the UI asks the thread for: a game's screen at a size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Want {
    pub system: String,
    pub rom: PathBuf,
    pub cover: Option<PathBuf>,
    pub w: i32,
    pub h: i32,
    /// For a handheld's display (`handheld`): the LCD look instead of the CRT's.
    pub lcd: bool,
    /// Only a TV without a live console desk may substitute the hardware for missing artwork.
    pub console_fallback: bool,
    /// The handheld's glass as it stands in its picture (`Body::quad`): the LCD picture is laid into it, tilted with it.
    pub quad: Option<ScreenQuads>,
    /// Played-game mode (`TvPlayed::Saved` vs `TvPlayed::Playing`), part of the cache key so toggling refreshes cleanly.
    pub played: crate::look_settings::TvPlayed,
}

/// The `cabinet-tv` thread and the screens it made. `get` never waits: it asks once and answers None until the
/// screen is there (or Some(None): the game has no picture at all, the TV shows the tube).
pub struct Loader {
    tx: Option<Sender<(u64, Want)>>,
    /// What the thread did with a wish: None skipped (a newer one came), Some(None) the game has no picture.
    rx: Option<Receiver<(u64, Want, Option<Option<Pic>>)>>,
    /// Optional UI wake-up called whenever the worker posts a finished picture (keeps idle at 0 fps).
    wake: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// Invalidating pictures keeps this worker; replies from earlier generations cannot refill its cache.
    generation: u64,
    data_dir: PathBuf,
    done: HashMap<Want, Option<std::rc::Rc<Pic>>>,
    order: VecDeque<Want>,
    asked: std::collections::HashSet<Want>,
}

impl Loader {
    pub fn new(data_dir: &Path) -> Loader {
        Loader { tx: None, rx: None, wake: None, generation: 0, data_dir: data_dir.to_path_buf(), done: HashMap::new(), order: VecDeque::new(), asked: Default::default() }
    }

    pub fn with_wake(data_dir: &Path, wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Loader {
        Loader { wake: Some(wake), ..Loader::new(data_dir) }
    }

    /// Picture files changed, possibly at the same paths. Keep one decoder thread, discard its stale results.
    pub fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.done.clear();
        self.order.clear();
        self.asked.clear();
    }

    fn start(&mut self) {
        let (tx, jobs) = channel::<(u64, Want)>();
        let (back, rx) = channel();
        let dir = self.data_dir.clone();
        let wake = self.wake.clone();
        let started = std::thread::Builder::new().name("cabinet-tv".into()).spawn(move || {
            while let Ok((mut generation, mut w)) = jobs.recv() {
                // Only the newest wish counts: a held direction asks for every game it passes.
                while let Ok((new_generation, newer)) = jobs.try_recv() {
                    let _ = back.send((generation, w, None));
                    generation = new_generation;
                    w = newer;
                }
                let pic = make(&dir, &w);
                if back.send((generation, w, Some(pic))).is_err() {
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

    /// Takes in what the thread finished; true when something new is there (the frame repaints).
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let mut any = false;
        while let Ok((generation, w, made)) = rx.try_recv() {
            // In particular, an old reply for the same Want must not clear the new generation's pending request.
            if generation != self.generation {
                continue;
            }
            self.asked.remove(&w);
            // Skipped for a newer wish: asked again when it is wanted again.
            let Some(pic) = made else { continue };
            self.order.push_back(w.clone());
            self.done.insert(w, pic.map(std::rc::Rc::new));
            while self.order.len() > KEEP {
                if let Some(old) = self.order.pop_front() {
                    self.done.remove(&old);
                }
            }
            any = true;
        }
        any
    }

    /// The screen for `w`: Some(Some) ready, Some(None) the game has no picture, None not made yet (asked now).
    pub fn get(&mut self, w: &Want) -> Option<Option<std::rc::Rc<Pic>>> {
        if let Some(p) = self.done.get(w) {
            return Some(p.clone());
        }
        if !self.asked.contains(w) {
            if self.tx.is_none() {
                self.start();
            }
            if let Some(tx) = &self.tx {
                if tx.send((self.generation, w.clone())).is_ok() {
                    self.asked.insert(w.clone());
                }
            }
        }
        None
    }

    /// Something asked for is still being made (the frames go on until it is there).
    pub fn waiting(&self) -> bool {
        !self.asked.is_empty()
    }

    /// Made synchronously, for snapshots (no thread, no wait).
    pub fn settle(&mut self, w: &Want) {
        let pic = make(&self.data_dir, w);
        self.order.push_back(w.clone());
        self.done.insert(w.clone(), pic.map(std::rc::Rc::new));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalidation_reuses_the_worker_and_ignores_old_replies_for_the_same_picture() {
        let dir = crate::testutil::TestDir::new("tv-generation");
        let want = Want { system: "snes".into(), rom: PathBuf::from("Game.sfc"), cover: None, w: 4, h: 4, lcd: false, console_fallback: true, quad: None, played: crate::look_settings::TvPlayed::Saved };
        let mut loader = Loader::new(&dir);
        // Use the worker's real channels, controlling when it answers instead of racing the filesystem decoder.
        let (tx, jobs) = channel();
        let (back, rx) = channel();
        loader.tx = Some(tx);
        loader.rx = Some(rx);
        let cached = Want { rom: PathBuf::from("Cached.sfc"), ..want.clone() };
        loader.done.insert(cached.clone(), None);
        loader.order.push_back(cached);
        assert!(loader.get(&want).is_none());
        let (old_generation, old_want) = jobs.recv().unwrap();

        loader.invalidate();
        assert!(loader.done.is_empty() && loader.order.is_empty() && !loader.waiting());
        assert!(loader.get(&want).is_none());
        let (new_generation, new_want) = jobs.recv().unwrap();
        assert_ne!(old_generation, new_generation, "new work still uses the existing worker's channel");

        back.send((old_generation, old_want.clone(), Some(Some(Pic::new(4, 4, 0xffff0000))))).unwrap();
        back.send((old_generation, old_want, None)).unwrap();
        assert!(!loader.poll(), "old completed and skipped replies request no repaint");
        assert!(loader.done.is_empty(), "an old image cannot refill the new cache");
        assert!(loader.waiting(), "nor clear the same Want's new pending request");

        back.send((new_generation, new_want, Some(Some(Pic::new(4, 4, 0xff0000ff))))).unwrap();
        assert!(loader.poll());
        assert!(!loader.waiting());
        let pic = loader.get(&want).unwrap().unwrap();
        assert_eq!(pic.px[0], 0xff0000ff, "only the new generation's blue image is published");
        assert!(matches!(jobs.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)), "no duplicate job after the stale reply");
    }

    #[test]
    fn the_tv_has_a_glass_and_the_body_is_solid_or_clear() {
        let t = template();
        let (_, _, gw, gh) = t.glass;
        assert!(gw > 30 && gh > 25, "{:?}", t.glass);
        assert!(t.body.px.iter().all(|p| p >> 24 == 0 || p >> 24 == 0xff));
        let b = body(2.5);
        assert_eq!(b.mask.len(), (b.glass.2 * b.glass.3) as usize);
        assert!(b.mask.iter().filter(|m| **m).count() as i32 > b.glass.2 * b.glass.3 * 3 / 4);
        assert!(!b.pic.px.iter().any(|p| p & 0xffffff == GLASS && p >> 24 != 0), "no magenta left");
    }

    #[test]
    fn the_crt_look_keeps_the_picture_recognisable() {
        // Left half red, right half blue: after the look the left is still red, the right blue, rows alternate.
        let img = Image { w: 64, h: 48, px: (0..64 * 48).map(|i| if i % 64 < 32 { 0xd02020 } else { 0x2020d0 }).collect() };
        let p = crt(&img, 100, 80);
        let at = |x: i32, y: i32| p.px[(y * 100 + x) as usize];
        let red = |c: u32| c >> 16 & 0xff;
        let blue = |c: u32| c & 0xff;
        assert!(red(at(25, 40)) > 150 && blue(at(25, 40)) < 60);
        assert!(blue(at(75, 40)) > 120 && red(at(75, 40)) < 60);
        assert!(red(at(25, 41)) < red(at(25, 40)) || red(at(25, 40)) < red(at(25, 41)), "scanlines");
        assert!(red(at(2, 2)) < red(at(25, 40)), "darker at the rim");
        assert_eq!(crt(&Image { w: 0, h: 0, px: vec![] }, 10, 10).px[0] & 0xffffff, TUBE);
    }

    #[test]
    fn a_live_desk_prevents_the_tube_from_repeating_the_console_even_from_cache() {
        let dir = crate::testutil::TestDir::new("desk-tube");
        let mut loader = Loader::new(&dir);
        for system in ["gba", "nds", "snes", "psx"] {
            let single = Want { system: system.into(), rom: dir.join("Game"), cover: None, w: 90, h: 70,
                lcd: false, console_fallback: true, quad: None, played: crate::look_settings::TvPlayed::Saved };
            let desk = Want { console_fallback: false, ..single.clone() };
            loader.settle(&single);
            assert!(matches!(loader.get(&single), Some(Some(_))), "{system}: single-screen fallback");
            loader.settle(&desk);
            assert!(matches!(loader.get(&desk), Some(None)), "{system}: console duplicated in the TV");
            assert!(matches!(loader.get(&single), Some(Some(_))), "{system}: single-screen fallback lost");
        }
    }

    #[test]
    fn a_game_without_pictures_shows_its_console_on_the_tube() {
        let p = console_screen("snes", 90, 70).expect("the SNES has a picture");
        let tube = p.px.iter().filter(|c| **c & 0xffffff == TUBE).count();
        let lit = p.px.iter().filter(|c| (*c >> 16 & 0xff) > 90 || (*c >> 8 & 0xff) > 90 || (*c & 0xff) > 90).count();
        assert!(lit > 300, "the console shows: {lit} light pixels, {tube} of the tube");
        assert!(console_screen("no-such-system", 90, 70).is_none());
    }

    #[test]
    fn a_tv_too_small_to_read_is_left_out() {
        assert!(scale_for(400, 300, 2.5).is_some());
        assert!(scale_for(60, 50, 2.5).is_none());
        let f = scale_for(150, 1000, 2.5).unwrap();
        assert!(template().body.w as f32 * f <= 150.0 + 0.01);
    }

    /// A game the player has played shows where they left it, even with a downloaded screenshot (04.12.2026, on
    /// the RG Rotate: Golden Sun showed the screenshot's battle instead of the options screen he had just quit on).
    #[test]
    fn the_picture_is_the_players_own_moment_then_the_screenshot_then_the_cover() {
        let d = crate::testutil::TestDir::new("tv-source");
        let rom = Path::new("/roms/snes/Game (USA).sfc");
        let cover = d.join("cover.png");
        assert_eq!(source(&d, "snes", rom, Some(&cover)), None, "nothing at all");
        std::fs::write(&cover, b"x").unwrap();
        assert_eq!(source(&d, "snes", rom, Some(&cover)), Some(cover.clone()));
        let snap = crate::game_pictures::path(&d, crate::game_pictures::Kind::Snap, "snes", rom);
        std::fs::create_dir_all(snap.parent().unwrap()).unwrap();
        std::fs::write(&snap, b"x").unwrap();
        assert_eq!(source(&d, "snes", rom, Some(&cover)), Some(snap.clone()), "never played: the screenshot");
        let frame = crate::lastframe::frame_path(&d, "snes", rom);
        std::fs::create_dir_all(frame.parent().unwrap()).unwrap();
        std::fs::write(&frame, b"x").unwrap();
        assert_eq!(source(&d, "snes", rom, Some(&cover)), Some(frame), "played: the player's own last moment");
    }

    /// 04.12.2026, on the RG Rotate (720x720): the GBA stood tilted in the TV's place, its game sat straight in the
    /// tilted glass. Every handheld whose glass is tilted shows its game tilted with it: a picture red above, blue below
    /// has its border at the glass's own slope (between its top and bottom edges'), on the square and the Mini V2's size. No test looked at the picture
    /// inside the glass before, only at the glass.
    #[test]
    fn a_handhelds_game_tilts_with_its_glass() {
        let mut img = Image { w: 160, h: 144, px: vec![0xff_e02020; 160 * 144] };
        for p in &mut img.px[160 * 72..] {
            *p = 0xff_2020e0;
        }
        let slope = |pts: &[(f32, f32)]| {
            let n = pts.len() as f32;
            let (mx, my) = (pts.iter().map(|p| p.0).sum::<f32>() / n, pts.iter().map(|p| p.1).sum::<f32>() / n);
            let (sxy, sxx) = pts.iter().fold((0.0, 0.0), |(a, b), p| (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx) * (p.0 - mx)));
            sxy / sxx.max(1e-6)
        };
        let mut tilted = 0;
        let mut wrong = Vec::new();
        for (w, h) in [(216, 140), (330, 214)] {
            for system in ["gb", "gbc", "gba", "gamegear", "ngpc", "atarilynx", "wonderswan", "psp", "gbav"] {
                let (sprite, d) = handheld(system).unwrap();
                let body = handheld_body(sprite, d.at, d.fuzz, d.lit, w, h).unwrap();
                let (_, _, gw, gh) = body.glass;
                let screen = lcd_for(&img, gw, gh, body.quad);
                let glass = |x: i32, y: i32| body.mask[(y * gw + x) as usize];
                let blue = |x: i32, y: i32| {
                    let p = screen.px[(y * screen.w + x) as usize];
                    (p & 0xff) > (p >> 16 & 0xff) + 40
                };
                let (mut top, mut bottom, mut border) = (Vec::new(), Vec::new(), Vec::new());
                for x in gw / 5..gw * 4 / 5 {
                    let Some(t) = (0..gh).find(|&y| glass(x, y)) else { continue };
                    top.push((x as f32, t as f32));
                    if let Some(b) = (0..gh).rev().find(|&y| glass(x, y)) {
                        bottom.push((x as f32, b as f32));
                    }
                    if let Some(b) = (t..gh).find(|&y| glass(x, y) && blue(x, y)) {
                        border.push((x as f32, b as f32));
                    }
                }
                if top.len() < 8 || border.len() < 8 {
                    continue;
                }
                // In perspective its top and bottom edges slope differently; the picture's middle line runs between them.
                let (st, sb) = ((slope(&top) + slope(&bottom)) / 2.0, slope(&border));
                if st.abs() < 0.08 {
                    continue;
                }
                tilted += 1;
                if (sb - st).abs() > 0.08 {
                    wrong.push(format!("{system} {w}x{h}: glass slope {st:.2}, the game's border {sb:.2}"));
                }
            }
        }
        assert!(tilted >= 4, "tilted handhelds checked: {tilted}");
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// ArmGBA (and DSperate) keep their moments apart; the TV shows the newest of them and the
    /// other cores', the one Continue takes the player back to, never an older one of another core.
    #[test]
    fn the_newest_moment_of_the_cores_is_the_players_own() {
        let d = crate::testutil::TestDir::new("tv-moments");
        let (legacy, armgba) = (d.join("gba/Game"), d.join("gba/.cores/armgba/Game"));
        let preview = |base: &Path| crate::slots::auto_previews(&crate::slots::auto_path(base))[0].clone();
        let kept = d.join("frames/gba/Game.png");
        let write = |p: &Path, secs: u64| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let f = std::fs::File::create(p).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000 + secs)).unwrap();
        };
        write(&preview(&legacy), 10);
        write(&preview(&armgba), 20);
        assert_eq!(own_moment_in(&[legacy.clone(), armgba.clone()], &kept), Some(preview(&armgba)), "armGBA's is newer");
        write(&preview(&legacy), 30);
        assert_eq!(own_moment_in(&[legacy.clone(), armgba.clone()], &kept), Some(preview(&legacy)), "the other core's is newer");
        assert_eq!(own_moment_in(&[d.join("none/Game")], &kept), None, "no moment at all");
    }

    /// The 0.9 idea (04.12.2026): the TV matches the game's console, by its era; aliases go with their console,
    /// what has no single era keeps today's TV.
    #[test]
    fn the_tv_matches_the_consoles_era() {
        for (system, model) in [
            ("nes", TvModel::Wood80s),
            ("snes", TvModel::Wood80s),
            ("megadrive", TvModel::Wood80s),
            ("genesis", TvModel::Wood80s),
            ("pcengine", TvModel::Wood80s),
            ("psx", TvModel::Black90s),
            ("n64", TvModel::Black90s),
            ("saturn", TvModel::Black90s),
            ("dreamcast", TvModel::Black90s),
            ("ps2", TvModel::Silver2000s),
            ("gamecube", TvModel::Silver2000s),
            ("xbox", TvModel::Silver2000s),
            ("wii", TvModel::Silver2000s),
            ("arcade", TvModel::Arcade),
            ("fbneo", TvModel::Arcade),
            ("fba", TvModel::Arcade),
            ("mame", TvModel::Arcade),
            ("cps1", TvModel::Arcade),
            ("cps2", TvModel::Arcade),
            ("cps3", TvModel::Arcade),
            ("naomi", TvModel::Arcade),
            ("atomiswave", TvModel::Arcade),
            ("model2", TvModel::Arcade),
            ("model3", TvModel::Arcade),
            ("daphne", TvModel::Arcade),
            ("neogeo", TvModel::Wood80s),
            ("ports", TvModel::Today),
            ("", TvModel::Today),
        ] {
            assert_eq!(TvModel::of(system), model, "{system}");
        }
    }

    /// Every era TV stands in today's TV's box at every size the Cabinet draws it (so the case and the console beside it
    /// keep their room, a wider model touched the console), as large as fits; its glass is there and big,
    /// and the marker colour never shows: also below one screen pixel a template pixel, where it is averaged down.
    #[test]
    fn every_era_tv_fits_todays_box_with_a_clean_glass_at_every_size() {
        let today = &template().body;
        for model in [TvModel::Wood80s, TvModel::Black90s, TvModel::Silver2000s, TvModel::Arcade] {
            for f in [0.8f32, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.5, 7.0] {
                let b = body_for(model, f);
                let (bw, bh) = ((today.w as f32 * f).round() as i32, (today.h as f32 * f).round() as i32);
                assert!(b.pic.w <= bw && b.pic.h <= bh, "{model:?} at {f}: {}x{} over the box {bw}x{bh}", b.pic.w, b.pic.h);
                assert!(b.pic.w >= bw - 2 || b.pic.h >= bh - 2, "{model:?} at {f}: {}x{} fills the box {bw}x{bh}", b.pic.w, b.pic.h);
                let glass = b.mask.iter().filter(|m| **m).count() as i32;
                // The glass's box is the mask's: glass on each of its four edges, none of the body's tube outside it
                // (a glass column left of the box was a dark strip along the game).
                let (gw, gh) = (b.glass.2, b.glass.3);
                let at = |x: i32, y: i32| b.mask[(y * gw + x) as usize];
                assert!((0..gw).any(|x| at(x, 0)) && (0..gw).any(|x| at(x, gh - 1)), "{model:?} at {f}: glass box {:?} too tall", b.glass);
                assert!((0..gh).any(|y| at(0, y)) && (0..gh).any(|y| at(gw - 1, y)), "{model:?} at {f}: glass box {:?} too wide", b.glass);
                assert!(glass * 2 > b.glass.2 * b.glass.3, "{model:?} at {f}: glass {glass} of {:?}", b.glass);
                let magenta = b.pic.px.iter().filter(|&&p| p >> 24 != 0 && (p >> 16 & 255) > 200 && (p >> 8 & 255) < 80 && (p & 255) > 200).count();
                assert_eq!(magenta, 0, "{model:?} at {f}: marker pixels on the body");
                let pinkish = b.pic.px.iter().filter(|&&p| p >> 24 != 0 && (p >> 16 & 255) > (p >> 8 & 255) + 60 && (p & 255) > (p >> 8 & 255) + 60).count();
                assert!(pinkish * 200 < b.pic.px.len(), "{model:?} at {f}: {pinkish} pink pixels (the marker mixed into the bezel)");
            }
        }
    }

    /// Between whole factors an era TV's thin lines keep one weight (at the Brick's 1.16 nearest drew the wood
    /// TV's grille lines one and two pixels wide by turns, uneven bands): every one-pixel line of a template, white on
    /// black, comes out with the same light in the screen pixels it covers, the factor's worth.
    #[test]
    fn an_era_tvs_thin_lines_keep_one_weight_between_whole_factors() {
        let (w, h) = (60u32, 4u32);
        let px = (0..w * h).map(|i| if (i % w) % 3 == 0 { 0xffff_ffff } else { 0xff00_0000 }).collect();
        let t = Template { body: Sprite { w, h, px }, glass: (0, 0, 0, 0) };
        for f in [1.16f32, 1.63, 2.5] {
            let b = art::body_of(&t, f, true);
            let light: Vec<f32> = (0..b.pic.w).map(|x| (b.pic.px[x as usize] >> 8 & 255) as f32 / 255.0).collect();
            for line in (0..w).step_by(3).skip(1).take(15) {
                // The screen pixels the line touches (it is alone in a black run of two on each side).
                let (a, z) = (((line as f32 - 0.9) * f) as usize, (((line as f32 + 1.9) * f).ceil() as usize).min(light.len()));
                let got: f32 = light[a..z].iter().sum();
                assert!((got - f).abs() < 0.08, "line {line} at {f}: {got} of light, the factor is {f}");
            }
        }
    }

    /// The hand test's idea (16.11.2026): a handheld system's game shows on its handheld in the TV's place, a console's on the TV.
    /// Every handheld gets its own picture with a display big enough to see the game, inside the TV's size.
    #[test]
    fn handheld_games_show_on_their_handheld_with_the_game_on_its_display() {
        for system in ["gb", "gbc", "gba", "gamegear", "ngp", "ngpc", "atarilynx", "wonderswan", "wonderswancolor", "nds", "3ds", "psp", "megaduck", "gbav", "j2me"] {
            let (sprite, d) = handheld(system).unwrap_or_else(|| panic!("{system}: a handheld"));
            // The TV's size on the Mini V2 (3 screen pixels a template pixel).
            let t = template();
            let (w, h) = ((t.body.w * 3) as i32, (t.body.h * 3) as i32);
            let body = handheld_body(sprite, d.at, d.fuzz, d.lit, w, h).unwrap_or_else(|| panic!("{system}: its display is found"));
            assert!(body.pic.w <= w && body.pic.h <= h, "{system}: inside the TV's place");
            assert!(body.pic.w >= w * 3 / 5 || body.pic.h >= h * 3 / 5, "{system}: as big as the place allows");
            let (gx, gy, gw, gh) = body.glass;
            assert!(gx >= 0 && gy >= 0 && gx + gw <= body.pic.w && gy + gh <= body.pic.h, "{system}: the display on the handheld");
            let lit = body.mask.iter().filter(|m| **m).count();
            assert!(gw >= 30 && gh >= 24 && lit * 3 >= body.mask.len(), "{system}: a display to see the game on ({gw} x {gh}, {lit} lit)");
            assert!(lit * 2 <= (body.pic.w * body.pic.h) as usize, "{system}: the display, not the whole handheld");
        }
        for system in ["snes", "nes", "psx", "ps2", "n64", "megadrive", "arcade", ""] {
            assert!(handheld(system).is_none(), "{system}: on the TV");
        }
    }

    #[test]
    fn played_game_tv_mode_switches_between_saved_moment_and_playing_view() {
        use crate::look_settings::TvPlayed;
        let d = crate::testutil::TestDir::new("tv-played-source");
        let rom = d.join("Super Metroid.sfc");
        let kept = crate::lastframe::frame_path(&d, "snes", &rom);
        let snap = crate::game_pictures::path(&d, crate::game_pictures::Kind::Snap, "snes", &rom);
        let cover = d.join("cover.png");
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::create_dir_all(snap.parent().unwrap()).unwrap();
        std::fs::write(&kept, b"saved-spot").unwrap();
        std::fs::write(&snap, b"gameplay-snap").unwrap();
        std::fs::write(&cover, b"box-cover").unwrap();

        // Default (Saved): played game shows the player's own saved moment ("Where you left off").
        assert_eq!(source_for(&d, "snes", &rom, Some(&cover), TvPlayed::Saved), Some(kept.clone()));
        // Playing mode: played game skips the saved spot and shows the same view as an unplayed game (Snap, else cover).
        assert_eq!(source_for(&d, "snes", &rom, Some(&cover), TvPlayed::Playing), Some(snap.clone()));
        std::fs::remove_file(&snap).unwrap();
        assert_eq!(source_for(&d, "snes", &rom, Some(&cover), TvPlayed::Playing), Some(cover.clone()));
        assert_eq!(source_for(&d, "snes", &rom, Some(&cover), TvPlayed::Saved), Some(kept));
    }

    #[test]
    fn a_handhelds_display_shows_the_game_sharp_and_flat() {
        let img = Image { w: 4, h: 4, px: vec![0xff0000; 16] };
        let p = lcd(&img, 10, 8);
        assert_eq!((p.w, p.h), (10, 8));
        // No scanlines, no darker rim: every pixel is the picture's own (a touch dimmer).
        assert!(p.px.iter().all(|&c| c == p.px[0]) && p.px[0] & 0xff0000 > 0xe00000, "{:x}", p.px[0]);
    }

    fn quad_point(q: &Quad, u: f32, v: f32) -> (i32, i32) {
        // Bilinear sample inside the quad (close enough to projective for centre and edge probes).
        let top = (q[0].0 as f32 * (1.0 - u) + q[1].0 as f32 * u, q[0].1 as f32 * (1.0 - u) + q[1].1 as f32 * u);
        let bot = (q[3].0 as f32 * (1.0 - u) + q[2].0 as f32 * u, q[3].1 as f32 * (1.0 - u) + q[2].1 as f32 * u);
        ((top.0 * (1.0 - v) + bot.0 * v).round() as i32, (top.1 * (1.0 - v) + bot.1 * v).round() as i32)
    }

    #[test]
    fn dual_screen_handhelds_get_two_distinct_tilted_quads_and_warp_map() {
        for system in ["nds", "3ds"] {
            let (sprite, d) = handheld(system).unwrap();
            for (w, h) in [(456, 320), (203, 142)] {
                let body = handheld_body(sprite, d.at, d.fuzz, d.lit, w, h).unwrap();
                let Some(ScreenQuads::Two([top, bot])) = body.quad else {
                    panic!("{system} {w}x{h}: expected two screen quads, got {:?}", body.quad);
                };
                let top_cy = (top[0].1 + top[1].1 + top[2].1 + top[3].1) as f32 / 4.0;
                let bot_cy = (bot[0].1 + bot[1].1 + bot[2].1 + bot[3].1) as f32 / 4.0;
                assert!(bot_cy > top_cy + 20.0, "{system} {w}x{h}: bottom quad ({bot_cy}) must be well below top ({top_cy})");
                assert!(top[1].1 > top[0].1 && bot[1].1 > bot[0].1, "{system} {w}x{h}: both quads tilt clockwise with the handheld");
                let warp = body.warp.as_ref().expect("dual-screen warp map");
                assert_eq!(warp.len(), (body.glass.2 * body.glass.3) as usize);
            }
        }
        // Single-screen handhelds keep ScreenQuads::One and TVs keep None.
        for system in ["gba", "gb", "psp"] {
            let (sprite, d) = handheld(system).unwrap();
            let body = handheld_body(sprite, d.at, d.fuzz, d.lit, 330, 214).unwrap();
            assert!(matches!(body.quad, Some(ScreenQuads::One(_))), "{system}: expected single quad, got {:?}", body.quad);
        }
        assert!(body(2.5).quad.is_none());
    }

    #[test]
    fn dual_screen_stacked_frame_projects_cleanly_into_both_tilted_screens() {
        // 256x384 stacked test image: top half red with white border, bottom half blue with green centre circle.
        let (iw, ih) = (256u32, 384u32);
        let half = ih / 2;
        let mut px = vec![0u32; (iw * ih) as usize];
        for y in 0..half {
            for x in 0..iw {
                let border = x < 20 || x >= iw - 20 || y < 16 || y >= half - 16;
                px[(y * iw + x) as usize] = if border { 0xffff_ffff } else { 0xffe0_2020 };
            }
        }
        let (cx, cy, r) = (iw as f32 / 2.0, half as f32 + half as f32 / 2.0, 42.0f32);
        for y in half..ih {
            for x in 0..iw {
                let inside = (x as f32 - cx).hypot(y as f32 - cy) <= r;
                px[(y * iw + x) as usize] = if inside { 0xff20_e020 } else { 0xff20_40e0 };
            }
        }
        let img = Image { w: iw, h: ih, px };
        let ch = |c: u32| ((c >> 16 & 0xff) as i32, (c >> 8 & 0xff) as i32, (c & 0xff) as i32);

        for system in ["nds", "3ds"] {
            let (sprite, d) = handheld(system).unwrap();
            for (bw, bh) in [(456, 320), (203, 142)] {
                let body = handheld_body(sprite, d.at, d.fuzz, d.lit, bw, bh).unwrap();
                let Some(ScreenQuads::Two([top, bot])) = body.quad else {
                    panic!("{system} {bw}x{bh}: expected two quads");
                };
                let (gx, gy, gw, gh) = body.glass;
                let screen = lcd_for(&img, gw, gh, body.quad);
                let mut composed = body.pic.clone();
                show(&mut composed, body.glass, &body.mask, &screen, 255);
                let at = |x: i32, y: i32| composed.px[((gy + y) * composed.w + gx + x) as usize];

                // Top screen centre is red, and all four inner edges show the white border.
                let (tcx, tcy) = quad_point(&top, 0.5, 0.5);
                let (r, g, b) = ch(at(tcx, tcy));
                assert!(r > 160 && g < 60 && b < 60, "{system} {bw}x{bh}: top centre expected red, got ({r},{g},{b})");
                for (name, (u, v)) in [("top", (0.5, 0.04)), ("bottom", (0.5, 0.96)), ("left", (0.04, 0.5)), ("right", (0.96, 0.5))] {
                    let (ex, ey) = quad_point(&top, u, v);
                    let (er, eg, eb) = ch(at(ex, ey));
                    assert!(er > 180 && eg > 180 && eb > 180, "{system} {bw}x{bh}: top {name} edge expected white border at ({ex},{ey}), got ({er},{eg},{eb})");
                }

                // Bottom screen centre is green (centred circle not shifted/chopped), surrounding interior is blue.
                let (bcx, bcy) = quad_point(&bot, 0.5, 0.5);
                let (r, g, b) = ch(at(bcx, bcy));
                assert!(g > 160 && r < 60 && b < 60, "{system} {bw}x{bh}: bottom centre expected green, got ({r},{g},{b})");
                for (name, (u, v)) in [("left", (0.12, 0.5)), ("right", (0.88, 0.5)), ("top", (0.5, 0.12)), ("bottom", (0.5, 0.88))] {
                    let (bx, by) = quad_point(&bot, u, v);
                    let (br, bg, bb) = ch(at(bx, by));
                    assert!(bb > 160 && br < 60 && bg < 80, "{system} {bw}x{bh}: bottom {name} expected blue at ({bx},{by}), got ({br},{bg},{bb})");
                }
            }
        }
    }

    #[test]
    fn dual_screen_handles_side_by_side_gapped_pillarboxed_single_and_live_warp() {
        let ch = |c: u32| ((c >> 16 & 0xff) as i32, (c >> 8 & 0xff) as i32, (c & 0xff) as i32);
        let (nds_sp, nds_d) = handheld("nds").unwrap();
        let nds_body = handheld_body(nds_sp, nds_d.at, nds_d.fuzz, nds_d.lit, 456, 320).unwrap();
        let Some(ScreenQuads::Two([nds_top, nds_bot])) = nds_body.quad else { panic!("nds two quads") };
        let (gw, gh) = (nds_body.glass.2, nds_body.glass.3);
        let probe = |pic: &Pic, q: &Quad, u: f32, v: f32| {
            let (x, y) = quad_point(q, u, v);
            ch(pic.px[(y * pic.w + x) as usize])
        };

        // 1. Side-by-side (512x192): left red -> top quad, right blue -> bottom quad.
        let mut sbs = Image { w: 512, h: 192, px: vec![0; 512 * 192] };
        for y in 0..192 {
            for x in 0..512 {
                sbs.px[(y * 512 + x) as usize] = if x < 256 { 0xffe0_2020 } else { 0xff20_40e0 };
            }
        }
        let sbs_pic = lcd_for(&sbs, gw, gh, nds_body.quad);
        let (tr, _, tb) = probe(&sbs_pic, &nds_top, 0.5, 0.5);
        let (br, _, bb) = probe(&sbs_pic, &nds_bot, 0.5, 0.5);
        assert!(tr > 160 && tb < 60 && bb > 160 && br < 60, "side-by-side: top=({tr},{tb}) bot=({br},{bb})");

        // 2. Gapped stacked DS frame (256x448): top 192 red, middle 64 black gap, bottom 192 blue.
        let mut gap = Image { w: 256, h: 448, px: vec![0xff00_0000; 256 * 448] };
        for y in 0..192 {
            for x in 0..256 {
                gap.px[(y * 256 + x) as usize] = 0xffe0_2020;
                gap.px[((256 + y) * 256 + x) as usize] = 0xff20_40e0;
            }
        }
        let gap_pic = lcd_for(&gap, gw, gh, nds_body.quad);
        let (tr, _, _) = probe(&gap_pic, &nds_top, 0.5, 0.94);
        let (_, _, bb) = probe(&gap_pic, &nds_bot, 0.5, 0.06);
        assert!(tr > 160 && bb > 160, "hinge gap trimmed cleanly: top-bottom-edge r={tr}, bot-top-edge b={bb}");

        // 3. Single-screen landscape capture (256x192): shown on top quad, bottom quad stays dark TUBE.
        let single = Image { w: 256, h: 192, px: vec![0xff20_e020; 256 * 192] };
        let single_pic = lcd_for(&single, gw, gh, nds_body.quad);
        let (_, tg, _) = probe(&single_pic, &nds_top, 0.5, 0.5);
        let (bx, by) = quad_point(&nds_bot, 0.5, 0.5);
        assert!(tg > 160, "single landscape shown on top quad: g={tg}");
        assert_eq!(single_pic.px[(by * gw + bx) as usize] & 0xff_ffff, TUBE, "bottom quad stays dark LCD");

        // 4. 3DS 400x480 stacked with 40px black pillarboxes on the bottom half: trimmed so orange edges fill bottom quad.
        let (ds3_sp, ds3_d) = handheld("3ds").unwrap();
        let ds3_body = handheld_body(ds3_sp, ds3_d.at, ds3_d.fuzz, ds3_d.lit, 456, 320).unwrap();
        let Some(ScreenQuads::Two([_, ds3_bot])) = ds3_body.quad else { panic!("3ds two quads") };
        let mut ds3 = Image { w: 400, h: 480, px: vec![0xff00_0000; 400 * 480] };
        for y in 0..240 {
            for x in 0..400 {
                ds3.px[(y * 400 + x) as usize] = 0xff00_d0ff;
            }
            for x in 40..360 {
                ds3.px[((240 + y) * 400 + x) as usize] = 0xffff_9000;
            }
        }
        let ds3_pic = lcd_for(&ds3, ds3_body.glass.2, ds3_body.glass.3, ds3_body.quad);
        let (lr, lg, _) = probe(&ds3_pic, &ds3_bot, 0.04, 0.5);
        let (rr, rg, _) = probe(&ds3_pic, &ds3_bot, 0.96, 0.5);
        assert!(lr > 180 && lg > 90 && rr > 180 && rg > 90, "3DS pillarboxes trimmed: left=({lr},{lg}) right=({rr},{rg})");

        // 5. Live warp map routes top half of straight showcase frame to top quad and bottom half to bottom quad.
        let mut live = Pic::new(gw, gh, 0);
        for y in 0..gh {
            let c = if y < gh / 2 { 0xffe0_2020 } else { 0xff20_40e0 };
            for x in 0..gw {
                live.px[(y * gw + x) as usize] = c;
            }
        }
        let warped = warp_with(&live, nds_body.warp.as_ref().unwrap());
        let (tr, _, tb) = probe(&warped, &nds_top, 0.5, 0.5);
        let (br, _, bb) = probe(&warped, &nds_bot, 0.5, 0.5);
        assert!(tr > 180 && tb < 60 && bb > 180 && br < 60, "live warp_map_two: top=({tr},{tb}) bot=({br},{bb})");
    }
}
