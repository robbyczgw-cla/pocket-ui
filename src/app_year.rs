//! Part of the pocket-ui binary: "Your year on pocket-ui" (`pocket_ui::year_shelf`, docs/HISTORY.md "Your year"). The
//! review's counting and pages are `app_history`'s; this is what the year adds on the App's side:
//! - the **Stage** of the card on screen: its games' case fronts and spines made the way the Shelf look makes them
//!   (`box_front`, `spine_pic`, cached by the Cabinet), the TV of the console's era with the game's own picture (the
//!   Cabinet TV's loader, on its thread), the console's drawing, the photos read with the counting;
//! - the card's **animation time** and the frames it needs (`motion`: none with Motion off);
//! - **Y on the finale**: both posters made and written on a thread of their own (Screenshots › year), a toast after;
//! - the **Home row** from 15 December to 15 January and **one gentle toast** the first time in that window (the year
//!   it was shown kept in settings.json, `year_told`); otherwise the review never comes up unasked.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use pocket_ui::cabinet_art::Pic;
use pocket_ui::cabinet_tv::{self, Want};
use pocket_ui::cabinet_tv as tv_art;
use pocket_ui::history_page::ReviewPage;
use pocket_ui::image::Image;
use pocket_ui::media::Medium;
use pocket_ui::play_history as ph;
use pocket_ui::share_shelf::{self, Entry};
use pocket_ui::year_shelf::{self, Poster, PosterStage, Shown, Stage};

use super::{App, Item, Screen};

/// The year's window on Home: from this day of December to this day of January.
pub(crate) const WINDOW_FROM: u32 = 15;
pub(crate) const WINDOW_TO: u32 = 15;

/// The folder of the posters inside the screenshots' (the gallery and the web companion list it).
pub(crate) const FOLDER: &str = pocket_ui::gallery::YEAR_FOLDER;

/// What the App keeps for the year's cards.
#[derive(Default)]
pub(crate) struct YearUi {
    /// The photos of the review on screen, read with its counting (on the thread).
    pub photos: Vec<Option<Rc<Image>>>,
    /// The games of the card on screen as library items: (period's first day, card, w, h) they were found for.
    plan: Option<(PlanKey, Vec<Option<Item>>)>,
    /// The console card's TV: (system, rom, size) → the dark TV, the TV with the picture, the glass.
    tv: Option<(TvKey, Option<(Rc<Pic>, Rc<Pic>, (i32, i32, i32, i32))>)>,
    /// The TV's body for that key while its picture is still on its way (made once, not every frame).
    tv_body: Option<(TvKey, Rc<tv_art::Body>, Rc<Pic>)>,
    tv_loader: Option<cabinet_tv::Loader>,
    /// Posters are being made (a second Y waits for them).
    pub making: bool,
    /// settings.json's `year_told`: the year the gentle toast was shown.
    pub told: i32,
    /// Snapshots: the card painted this many seconds into its animation (None: at rest).
    pub at: Option<f32>,
    /// The year whose row Home should show, and the year of the Curator list's row (the Cabinet's Curator shelf: it
    /// turns to the new year on 1 February), as last seen (`year_tick`: Home is rebuilt when either changes).
    row: Option<(Option<i32>, Option<i32>)>,
    /// Whether the reviewed year has play in the log, for this (log, its sessions, year, today): `year_on_home` is
    /// asked on every tick and the log only changes when a session does. The log is held weakly, so its address can't
    /// be taken by a newer one while it is kept here.
    played: std::cell::RefCell<Option<(std::sync::Weak<pocket_ui::play_log::Log>, usize, i32, i64, bool)>>,
}

impl YearUi {
    /// `told`: settings.json's `year_told`.
    pub(crate) fn new(told: i32) -> YearUi {
        YearUi { told, ..Default::default() }
    }
}

type TvKey = (String, PathBuf, i32);
/// A card's games as found in the library: for these files on a canvas this size, with the library holding this many
/// games (a game copied back is looked for again).
type PlanKey = (Vec<String>, i32, i32, usize);

/// How the posters went: the folder they are in, or why not.
pub(crate) type Saved = Result<PathBuf, String>;

impl App {
    /// Now and the local day (the history's clock: a snapshot's own moment), worked out once for a check.
    fn year_now(&self) -> (u64, i64) {
        let now = self.curator.history.now.unwrap_or_else(pocket_ui::recents::now_secs);
        (now, ph::local_day(now, pocket_ui::appearance::utc_offset_now(now as i64)))
    }

    /// Home's row for the year: from 15 December to 15 January on a set clock, when something was played in that year
    /// (a player who began in January has no year before to look back on).
    pub(crate) fn year_on_home(&self) -> bool {
        let (now, today) = self.year_now();
        in_window(now, today) && self.history_shown() && self.year_played(review_year_of(today), today)
    }

    /// The year's review row of the Curator list: none while the clock was never set (a handheld that lost its clock
    /// would offer "Your 1969 so far").
    pub(crate) fn year_row(&self) -> Option<Item> {
        let (now, today) = self.year_now();
        let year = review_year_of(today);
        (clock_set(now) && self.year_played(year, today)).then_some(Item::Review(year))
    }

    /// Whether the log has play in `year` up to `today` (`play_history::has_play`), kept until the log, the year or the
    /// day changes.
    fn year_played(&self, year: i32, today: i64) -> bool {
        let Some(log) = pocket_ui::play_log::view() else { return false };
        if let Some((seen, n, y, t, played)) = self.year.played.borrow().as_ref() {
            if seen.as_ptr() == std::sync::Arc::as_ptr(&log) && (*n, *y, *t) == (log.sessions.len(), year, today) {
                return *played;
            }
        }
        let played = ph::has_play(&log, ph::Period::of(ph::Span::Year, ph::day_of(year, 6, 1)), today);
        *self.year.played.borrow_mut() = Some((std::sync::Arc::downgrade(&log), log.sessions.len(), year, today, played));
        played
    }

    /// The one gentle toast, the first time Home is shown in the window (never in a game, never twice a year).
    pub(crate) fn year_tick(&mut self) {
        // Home at rest, as the other one-time notes (`tell_new_names`): not under Settings, a game or the first start.
        if self.screen != Screen::Home || self.running.is_some() || self.setup.is_some() || self.settings_page.is_some() || !self.start_work.settled() {
            return;
        }
        // The window opened or closed while Home was up (midnight of 15 December or 16 January): its rows follow, the
        // selection stays on the same row.
        let year = self.review_year();
        let row = Item::Review(year);
        let want = self.year_on_home().then_some(year);
        // The Curator list's row follows the clock too: set after the start (network time), the Cabinet's Curator shelf
        // gets the year without waiting for another rebuild.
        let listed = self.year_row().and_then(|i| if let Item::Review(y) = i { Some(y) } else { None });
        // Only when the window opens or closes (or the year changes): a look whose Home has no such rows (Easy, Kids)
        // is never rebuilt over and over.
        let was = self.year.row.replace((want, listed));
        let changed = was.map(|w| w.0) != Some(want);
        let relisted = was.is_some_and(|w| w.1 != listed);
        let has = self.items.iter().find_map(|i| if let Item::Review(y) = i { Some(*y) } else { None });
        if relisted {
            // As when the log comes in (`history_tick`): the Cabinet's Curator shelf and Curator's lists follow.
            self.cases_look_changed();
            self.curator.touch();
        }
        if (changed && want != has) || relisted {
            let sel = self.items.get(self.sel).copied();
            self.rebuild();
            if let Some(at) = sel.and_then(|it| self.items.iter().position(|i| *i == it)) {
                self.sel = at;
                self.prev_sel = at;
            }
            self.request_redraw();
        }
        // Once a year, only where the row stands on the Home shown (not in a look that has no such rows), never over
        // the update tour, another notice or overlay (`shelf_alone`), while launching, or while asleep. Returning early
        // leaves `year.told` untouched so the greeting appears once the player returns to the free shelf.
        if !can_tell_year(
            self.items.contains(&row),
            self.year.told == year,
            self.toast.is_some(),
            self.tour.is_open() || self.tour.shown_this_run,
            self.sleep.state() == pocket_ui::sleep::State::Awake,
            self.launch_at.is_some() || self.pending_launch.is_some() || self.switch_to.is_some() || self.reapply.is_some(),
            self.shelf_alone(),
        ) {
            return;
        }
        self.year.told = year;
        self.toast = Some((format!("Your {year} on pocket-ui is ready: it's on Home"), Instant::now()));
        self.request_redraw();
        self.save_settings();
    }

    /// The cases, spines and pictures of the card on screen (`year_shelf::slots`).
    pub(crate) fn year_stage(&mut self, page: &ReviewPage, w: i32, h: i32) -> Stage {
        let mut stage = Stage { companion: self.companion.visible(), photos: self.year.photos.clone(), ..Default::default() };
        let Some(r) = page.review.as_ref().filter(|_| page.ready()) else { return stage };
        let Some(card) = r.cards.get(page.card) else { return stage };
        let slots = year_shelf::slots(r, card, w, h);
        let key: PlanKey = (slots.iter().map(|s| s.game.path.clone()).collect(), w, h, self.systems.iter().map(|s| s.games.len()).sum());
        if self.year.plan.as_ref().is_none_or(|(k, _)| *k != key) {
            // A search of the library per game, once per card and screen.
            let items: Vec<Option<Item>> = slots.iter().map(|s| self.year_item(&s.game.path)).collect();
            self.year.plan = Some((key, items));
        }
        let mut items = self.year.plan.as_ref().map(|(_, i)| i.clone()).unwrap_or_default();
        // The library may have changed since (a game copied or deleted moves the indices): each item found is checked
        // against its slot's file, and looked up again when it no longer matches. A game not found stays not found for
        // this card (no search every frame).
        for (slot, item) in slots.iter().zip(items.iter_mut()) {
            let moved = item.is_some_and(|it| !matches!(it, Item::Game(s, g) if self.systems.get(s).and_then(|sys| sys.games.get(g)).is_some_and(|x| x.path.as_os_str() == slot.game.path.as_str())));
            if moved {
                *item = self.year_item(&slot.game.path);
            }
        }
        if let Some((_, cached)) = self.year.plan.as_mut() {
            cached.clone_from(&items);
        }
        for (slot, item) in slots.iter().zip(items) {
            let Some(item) = item else {
                stage.games.push(Shown::default());
                continue;
            };
            let m = self.medium(item);
            let size = m.size();
            let front = slot.front.and_then(|(mh, mw)| self.box_front(item, year_shelf::fit_h(size, mh, mw)).2);
            let spine = slot.spine.then(|| self.spine_pic(item, m));
            stage.games.push(Shown { front, spine, size: Some(size) });
        }
        if let ph::Card::TopSystem { system, top, .. } = card {
            stage.console = pocket_ui::system_art::get(system);
            stage.tv = top.as_ref().and_then(|g| self.year_tv(system, &g.path, h));
        }
        if let ph::Card::Overview { .. } = card {
            if r.summary.is_empty() {
                stage.shelf = self.year_shelf_spines(5);
            }
        }
        if matches!(card, ph::Card::Finale { .. }) {
            stage.console = r.summary.systems.first().and_then(|s| pocket_ui::system_art::get(&s.system));
        }
        stage.shelf_count = self.systems.iter().map(|s| s.games.len()).sum();
        stage
    }

    /// The library's item for a file (the review's games may be gone from the card since).
    fn year_item(&self, path: &str) -> Option<Item> {
        self.systems.iter().enumerate().find_map(|(s, sys)| sys.games.iter().position(|g| g.path.as_os_str() == path).map(|g| Item::Game(s, g)))
    }

    /// The first games of the shelf as spines: what stands waiting on the card of a player who hasn't played yet.
    fn year_shelf_spines(&mut self, n: usize) -> Vec<Rc<Pic>> {
        let items: Vec<Item> = self.systems.iter().enumerate().flat_map(|(s, sys)| (0..sys.games.len()).map(move |g| Item::Game(s, g))).take(n).collect();
        items.into_iter().map(|it| {
            let m = self.medium(it);
            self.spine_pic(it, m)
        }).collect()
    }

    /// The console card's TV: the era's TV (`TvModel`), dark and with the game's picture on its glass (the same picture
    /// the Cabinet's TV shows: the player's own moment, else a screenshot or the cover, read on the TV's thread).
    fn year_tv(&mut self, system: &str, rom: &str, h: i32) -> Option<(Rc<Pic>, Rc<Pic>, (i32, i32, i32, i32))> {
        let f = year_shelf::pixel(h) + if h >= 700 { 2 } else { 1 };
        let key: TvKey = (system.to_string(), PathBuf::from(rom), f);
        if let Some((k, Some(tv))) = &self.year.tv {
            if *k == key {
                return Some(tv.clone());
            }
        }
        if self.year.tv_body.as_ref().is_none_or(|(k, ..)| *k != key) {
            let body = tv_art::body_for(tv_art::TvModel::of(system), f as f32);
            let dark = Rc::new(body.pic.clone());
            self.year.tv_body = Some((key.clone(), Rc::new(body), dark));
        }
        let (body, dark) = self.year.tv_body.as_ref().map(|(_, b, d)| (b.clone(), d.clone()))?;
        let (gw, gh) = (body.glass.2, body.glass.3);
        let cover = self.cover_file(system, std::path::Path::new(rom));
        let want = Want { system: system.to_string(), rom: PathBuf::from(rom), cover, w: gw, h: gh, lcd: false, console_fallback: true, quad: None, played: pocket_ui::look_settings::tv_played() };
        let data_dir = self.data_dir.clone();
        let inline = self.curator.history.here;
        let loader = self.year.tv_loader.get_or_insert_with(|| cabinet_tv::Loader::new(&data_dir));
        loader.poll();
        if inline && loader.get(&want).is_none() {
            loader.settle(&want);
        }
        match loader.get(&want) {
            None => {
                // Not there yet: frames until it is (a few, from the TV's thread); the dark TV meanwhile, made once.
                pocket_ui::motion::keep_alive(Instant::now() + Duration::from_millis(120));
                Some((dark.clone(), dark, body.glass))
            }
            Some(screen) => {
                let mut lit = body.pic.clone();
                if let Some(s) = screen {
                    tv_art::show(&mut lit, body.glass, &body.mask, &s, 255);
                }
                let tv = (dark, Rc::new(lit), body.glass);
                self.year.tv = Some((key, Some(tv.clone())));
                Some(tv)
            }
        }
    }

    /// Seconds since the card came up, as its animation sees them (`ANIM` and more with Motion off); frames are asked
    /// for until it is at rest.
    pub(crate) fn year_t(&self, page: &ReviewPage) -> f32 {
        let at_rest = year_shelf::ANIM + 1.0;
        if self.curator.history.here {
            return self.year.at.unwrap_or(at_rest);
        }
        if !pocket_ui::motion::allowed(pocket_ui::motion::Kind::Move) {
            return at_rest;
        }
        let Some(since) = page.since else { return at_rest };
        let scale = pocket_ui::motion::time_scale();
        let t = Instant::now().saturating_duration_since(since).as_secs_f32() / scale;
        if t < year_shelf::ANIM {
            pocket_ui::motion::keep_alive(since + Duration::from_secs_f32(year_shelf::ANIM * scale));
        }
        t
    }

    /// The photos of a counted review, as the cards paint them.
    pub(crate) fn year_photos(&mut self, photos: Vec<Option<Image>>) {
        self.year.photos = photos.into_iter().map(|p| p.map(Rc::new)).collect();
    }

    /// Y on the finale: both posters, made and written on a thread; a toast says how it went (`year_saved`).
    pub(crate) fn year_posters(&mut self, page: &ReviewPage) {
        if self.year.making {
            return;
        }
        let Some(r) = page.review.clone() else { return };
        let games = r.poster_games();
        let entries: Vec<Option<Entry>> = games.iter().map(|g| self.year_entry(&g.path)).collect();
        // The systems' names for the thread (it has no library): the period's consoles and the posters' games'.
        let mut ids: Vec<String> = r.summary.systems.iter().map(|s| s.system.clone()).chain(games.iter().map(|g| g.system.clone())).collect();
        ids.dedup();
        let names: Vec<(String, String, String)> = ids.iter().map(|id| (id.clone(), super::system_label(&self.systems, id), super::system_short(&self.systems, id))).collect();
        let stamp = pocket_ui::screenshot::Stamp::now();
        let dir = pocket_ui::screenshot::dir().join(FOLDER);
        let stamp = stamp.text();
        let console = r.summary.systems.first().and_then(|s| pocket_ui::system_art::get(&s.system));
        let job = move || write_posters(&r, entries, console, &names, &dir, &stamp);
        self.year.making = true;
        if self.curator.history.here {
            let saved = job();
            self.year_saved(saved);
            return;
        }
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new().name("year-posters".into()).spawn(move || {
            let _ = proxy.send_event(super::UserEvent::Curator(super::app_curator::Event::History(super::app_history::Counted::Saved(job()))));
        });
        if spawned.is_err() {
            self.year_saved(Err(format!("{}", "the posters' thread could not start")));
        }
    }

    /// A game of the review as a case for the posters (as Share my shelf makes it); None when it's no longer on the card.
    fn year_entry(&mut self, path: &str) -> Option<Entry> {
        let Some(Item::Game(s, gi)) = self.year_item(path) else { return None };
        let (name, title, rom) = (self.systems[s].name.clone(), self.systems[s].games[gi].name.clone(), self.systems[s].games[gi].path.clone());
        Some(Entry {
            medium: Medium::of(&name),
            stripe: super::stripe(&name),
            title,
            system_name: super::system_short(&self.systems, &name),
            console: pocket_ui::system_art::get(&name),
            cover_file: self.cover_file(&name, &rom),
            cover: None,
            stickers: self.case_stickers_of(&rom),
            seed: super::app_case_stickers::seed(&rom),
            system: name,
        })
    }

    /// The posters are written (or not): a toast says where.
    pub(crate) fn year_saved(&mut self, saved: Saved) {
        self.year.making = false;
        let msg = match saved {
            Ok(_) => "Saved to Screenshots › year: a phone poster and a square one",
            Err(why) => {
                eprintln!("year: posters not saved: {why}");
                "Couldn't save the posters: is the card full?"
            }
        };
        self.toast = Some((msg.into(), Instant::now()));
        self.request_redraw();
    }
}

impl App {
    /// `--snapshot year-posters[:short]`: the two posters of made-up history (as `curator:review`) at `out` and at `out`
    /// with "-square" before its ".png".
    pub(crate) fn year_posters_snapshot(&mut self, state: &str, out: &str) {
        let kind = if state.ends_with(":short") { "short" } else { "year" };
        self.history_snapshot("review", &["review", kind]);
        let Some(super::app_curator::Page::Review(p)) = self.curator.page.take() else {
            eprintln!("year-posters: no review");
            return;
        };
        let Some(r) = p.review.clone() else { return };
        let games = r.poster_games();
        let mut entries: Vec<Option<Entry>> = games.iter().map(|g| self.year_entry(&g.path)).collect();
        let systems = &self.systems;
        let names = |id: &str| (super::system_label(systems, id), super::system_short(systems, id));
        let mut text = pocket_ui::text::Text::new();
        pocket_ui::palette::set_blend(0);
        for e in entries.iter_mut().flatten() {
            e.cover = e.cover_file.as_deref().and_then(pocket_ui::image::load_image);
        }
        let console = r.summary.systems.first().and_then(|s| pocket_ui::system_art::get(&s.system));
        let stage = poster_stage(&mut text, &entries, console);
        for kind in Poster::ALL {
            let shot = year_shelf::poster(&mut text, &r, &stage, kind, &names);
            let out = std::path::Path::new(out);
            let path = if kind == Poster::Story { out.to_path_buf() } else { out.with_file_name(format!("{}-square.png", out.file_stem().map_or_else(|| "poster".into(), |s| s.to_string_lossy()))) };
            std::fs::write(&path, shot.png().expect("encode the poster")).expect("write the poster");
        }
    }
}

/// The posters' work, on their thread: the box art read, the cases made with this thread's own fonts in the dark
/// palette, both pictures painted, encoded and written atomically beside each other.
fn write_posters(r: &ph::Review, mut entries: Vec<Option<Entry>>, console: Option<&'static pocket_ui::system_art::Sprite>, names: &[(String, String, String)], dir: &std::path::Path, stamp: &str) -> Saved {
    let t0 = Instant::now();
    pocket_ui::palette::set_blend(0);
    let mut text = pocket_ui::text::Text::new();
    for e in entries.iter_mut().flatten() {
        e.cover = e.cover_file.as_deref().and_then(pocket_ui::image::load_image);
    }
    let stage = poster_stage(&mut text, &entries, console);
    let lookup = |id: &str| names.iter().find(|(s, _, _)| s == id).map_or_else(|| (id.to_string(), id.to_string()), |(_, l, s)| (l.clone(), s.clone()));
    // Both pictures made before either is written; a second that can't be written takes the first back: a pair or nothing.
    let mut pngs = Vec::new();
    for kind in Poster::ALL {
        let shot = year_shelf::poster(&mut text, r, &stage, kind, &lookup);
        pngs.push((kind, shot.png().ok_or("encode")?));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // A name neither picture has yet (" (2)" … as two screenshots in one second): a save never replaces an older poster,
    // and taking a half pair back only removes what this save wrote.
    let n = (1..1000).find(|&n| Poster::ALL.iter().all(|&k| !poster_path(dir, stamp, k, n).exists())).ok_or("no free name")?;
    let made: Vec<(PathBuf, Vec<u8>)> = pngs.into_iter().map(|(k, png)| (poster_path(dir, stamp, k, n), png)).collect();
    let mut written: Vec<PathBuf> = Vec::new();
    for (path, png) in &made {
        if let Err(e) = pocket_ui::fsutil::write_atomic(path, png) {
            for w in &written {
                if let Err(why) = std::fs::remove_file(w) {
                    eprintln!("year: half a pair left at {}: {why}", w.display());
                }
            }
            return Err(format!("{}: {e}", path.display()));
        }
        written.push(path.clone());
    }
    println!("year: posters for {} written in {:?}", r.title, t0.elapsed());
    Ok(dir.to_path_buf())
}

/// Where a poster goes: "pocket-ui year story <time>.png" (`gallery::year_poster_name`), " (n)" after the time for the
/// `n`th of one second, as screenshots are named.
pub(crate) fn poster_path(dir: &std::path::Path, stamp: &str, kind: Poster, n: u32) -> PathBuf {
    let name = pocket_ui::gallery::year_poster_name(kind.word()).unwrap_or("pocket-ui year");
    let more = if n > 1 { format!(" ({n})") } else { String::new() };
    dir.join(format!("{name} {stamp}{more}.png"))
}

/// The posters' cases: the most played game's front (about 420 px high), the next ones' spines (about 250); a game no
/// longer on the card keeps its place, without a picture.
pub(crate) fn poster_stage(text: &mut pocket_ui::text::Text, entries: &[Option<Entry>], console: Option<&'static pocket_ui::system_art::Sprite>) -> PosterStage {
    let top = entries.first().and_then(Option::as_ref).map(|e| {
        let pic = share_shelf::front_of(text, e, 4.0);
        let h = 420;
        pic.scaled_smooth(pic.w * h / pic.h.max(1), h)
    });
    let spines = entries
        .iter()
        .skip(1)
        .flatten()
        .map(|e| {
            let title = pocket_ui::media::printed_title(&e.title, true);
            let pic = pocket_ui::media::spine(text, e.medium, 2.0, e.look(), &title);
            let h = 250;
            pic.scaled_smooth(pic.w * h / pic.h.max(1), h)
        })
        .collect();
    PosterStage { top, spines, console }
}

/// The year the review row opens on the local day `today`: this one, the one just ended in January.
pub(crate) fn review_year_of(today: i64) -> i32 {
    let (y, m, _) = ph::civil(today);
    if m == 1 {
        y - 1
    } else {
        y
    }
}

/// Whether the clock `now` was ever set (`play_log::CLOCK_SET`): before it there is no year to speak of.
pub(crate) fn clock_set(now: u64) -> bool {
    now >= pocket_ui::play_log::CLOCK_SET
}

/// From 15 December to 15 January on the local day `today`, when the clock `now` was set (`play_log::CLOCK_SET`): a
/// handheld that lost its clock wakes on 1 January 1970, which must not open the window for "Your 1969".
pub(crate) fn in_window(now: u64, today: i64) -> bool {
    if !clock_set(now) {
        return false;
    }
    let (_, m, d) = ph::civil(today);
    (m == 12 && d >= WINDOW_FROM) || (m == 1 && d <= WINDOW_TO)
}

/// Pure gate for the once-a-year Home toast in `App::year_tick`: mirrors `app_warm::warm_can_show_on_shelf` so
/// the greeting only appears on the free Home shelf and never consumes `year.told` behind a notice or overlay.
fn can_tell_year(
    has_row: bool,
    already_told: bool,
    has_toast: bool,
    tour_open_or_shown: bool,
    awake: bool,
    launching: bool,
    shelf_alone: bool,
) -> bool {
    has_row && !already_told && !has_toast && !tour_open_or_shown && awake && !launching && shelf_alone
}

#[cfg(test)]
mod tests {
    use super::{can_tell_year, clock_set, in_window};
    use pocket_ui::play_history as ph;

    /// The window opens on 15 December and closes after 15 January, on the local day; a clock that was never set (1970,
    /// or any time before `CLOCK_SET`) never opens it, also on its own 1 January.
    #[test]
    fn the_window_needs_a_set_clock() {
        let at = |y, m, d| ((ph::day_of(y, m, d) * ph::DAY) as u64 + 12 * 3600, ph::day_of(y, m, d));
        for (y, m, d, open) in [(2026, 12, 14, false), (2026, 12, 15, true), (2026, 12, 31, true), (2027, 1, 1, true), (2027, 1, 15, true), (2027, 1, 16, false), (2026, 6, 1, false)] {
            let (now, today) = at(y, m, d);
            assert_eq!(in_window(now, today), open, "{y}-{m}-{d}");
        }
        let (now, today) = at(1970, 1, 1);
        assert!(!in_window(now, today), "an unset clock on 1 January 1970");
        let (now, today) = at(2023, 1, 2);
        assert!(!in_window(now, today), "before CLOCK_SET");
        assert!(!clock_set(600) && clock_set(pocket_ui::play_log::CLOCK_SET), "the Curator list's year row follows the same clock");
    }

    #[test]
    fn year_toast_waits_for_free_shelf_without_consuming_told() {
        assert!(can_tell_year(true, false, false, false, true, false, true));
        // Any overlay/notice (`!shelf_alone`), existing toast, launch, sleep, or tour defers the toast.
        assert!(!can_tell_year(true, false, false, false, true, false, false), "blocked when notice or overlay covers shelf");
        assert!(!can_tell_year(true, false, true, false, true, false, true), "blocked when another toast is showing");
        assert!(!can_tell_year(true, false, false, true, true, false, true), "blocked during/after update tour");
        assert!(!can_tell_year(true, false, false, false, false, false, true), "blocked while asleep");
        assert!(!can_tell_year(true, false, false, false, true, true, true), "blocked while launching");
        assert!(!can_tell_year(false, false, false, false, true, false, true), "blocked without Home review row");
        assert!(!can_tell_year(true, true, false, false, true, false, true), "never repeats once told");
    }
}
