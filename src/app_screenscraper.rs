//! The App's side of ScreenScraper (`pocket_ui::screenscraper`, docs/SCREENSCRAPER.md): Settings → Games → Box art &
//! downloads → ScreenScraper (On/Off, Sign in with X), and the quiet background run that follows the box art.
//!
//! * **After the box art, on its rules.** The run starts where the libretro covers' run ends or finds nothing to do
//!   (`auto_covers`): online, no game running, not while another picture job holds `covers::claim`, never with
//!   Pictures Off. A game that starts stops it (`background_io::paused`, inside `screenscraper::run_until`), and so does
//!   an update that looks on the card or installs (the shelf's daily look for a new version only reads the list and
//!   leaves it running); it goes on from the index after the game or the update (`screenscraper_resume`), and the log
//!   names what stopped it.
//!   Whether the artwork's card is there is asked on the run's thread: a card that is slow to answer, or out, holds up
//!   nothing on the shelf.
//! * **Spines first.** Four passes over the library: the spines (`box-2D-side`, what the shelf shows), then the box
//!   backs and the labels (`box-2D-back`, `support-texture`, `support-2D`, for the game box and the cartridge or
//!   disc), then missing box art, then missing title screens and screenshots
//!   (`sstitle`, `ss`) for the box's back. The description, genre and dates come with the game's `jeuInfos`
//!   (`screenscraper_facts`), and a card reads them on a thread (`screenscraper_card_facts`). Every pass asks each game only once
//!   (`screenscraper::Index`); a pass with nothing to fetch sends nothing.
//! * **The consoles' logos** for the systems' own spines (`Client::download_system_spine`) come before the first pass once the
//!   day's limit is known, else right after it: a big library's spines can use up a guest's days. Each console on the
//!   shelf is looked for once a run, by the name it is shown under. With Real spines Off none is, nor from the moment
//!   Kids Mode is on or Wi-Fi is gone.
//! * **What the row says** ([`RowState`]): the account, the run's progress, what it found or why it ended, the day's
//!   count. Kept while the program runs; the Setup page gets it when it opens and as it changes.
//! * **Sign in** checks the name and password once (`ssuserInfos`) on a thread before they are kept; a refused login
//!   is not kept.
//!
//! Every request is made on a thread of its own; the UI thread only reads the login file when the page opens.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use pocket_ui::media::system_spine;
use pocket_ui::screenscraper::{self, Ended, Face, Refusal, RowState, SystemSpineFetch};

use crate::{App, UserEvent};

/// The passes of a run, in order: what the shelf shows first. Last the title screen and a screenshot for the box's back
/// and the card. The libretro run comes first (`auto_covers`).
const PASSES: [&[Face]; 4] = [&[Face::BoxSide], &[Face::BoxBack, Face::SupportTexture, Face::Support], &[Face::Cover], &[Face::Title, Face::Snap]];

#[derive(Debug)]
pub(crate) enum ScreenScraperEvent {
    /// `pass`: which of [`PASSES`] (0: the spines).
    /// `pictures`: saved so far in this pass.
    /// `total_found`: cumulative pictures saved across all passes of this run.
    Progress { pass: usize, done: usize, total: usize, pictures: usize, total_found: usize, generation: u64 },
    /// Consoles' logos came in (the first at once, then in groups).
    Logos { generation: u64 },
    /// `generation`: the sign-in state the run started with (`ScreenScraperUi::generation`); a run of an account signed out since
    /// says nothing of the account.
    /// `held`: games a guest's brake left for tomorrow.
    /// `why`: what stopped it, when it ended `Stopped` (for the log).
    Done { pictures: usize, held: usize, ended: Ended, today: (u32, u32), user: String, generation: u64, why: Option<&'static str> },
    /// The artwork's card is out, or the artwork is being moved (`media_place`): nothing was asked. `due`: an earlier run
    /// is still to go on.
    CardOut { generation: u64, due: bool },
    /// The sign-in's answer: the account's numbers, or why not (None: no answer).
    /// The login is kept only when this is still the newest sign-in or out (`generation`), on the UI's side.
    /// `answer`: the account's numbers and the day's count as the limits use it (`Client::day_count`).
    SignedIn { answer: screenscraper::LoginAnswer, login: screenscraper::Login, generation: u64 },
    /// A card's facts, read on a thread (`screenscraper_card_facts`): for the card of `path`, if it is still open.
    Facts { path: PathBuf, facts: Box<pocket_ui::screenscraper_facts::Facts> },
}

/// ScreenScraper while the program runs.
#[derive(Default)]
pub(crate) struct ScreenScraperUi {
    pub(crate) row: RowState,
    running: bool,
    cancel: Arc<AtomicBool>,
    /// Kids Mode was seen on during the run: no further logo is asked for (`logos_may_go`).
    kids_began: Arc<AtomicBool>,
    /// The spines' pass of the running run: (done, total), for the shelf's small line.
    spines: Option<(usize, usize)>,
    /// When and at how many saved pictures the shelf last looked for new spines during this run.
    spine_refresh: Option<(Instant, usize)>,
    /// The last run ended for the day (the daily limit, the guest's brake): the shelf says the rest comes tomorrow.
    resting: bool,
    /// Counts sign-ins and sign-outs: a run's end from before one is not the account's.
    generation: u64,
    /// The last run was stopped (a game, an update on the card, the artwork's card out) and goes on from its index when the
    /// card is free again ([`App::screenscraper_resume`]), or a run was asked for while a game, an update or the covers'
    /// run had the card and starts then.
    stopped: bool,
    /// A new trigger (sign-in, toggling real spines/labels/backs, switching back On) arrived while a previous worker
    /// was still running or cancelling; launch a fresh run as soon as that worker reports `Done`.
    pending_rerun: bool,
    /// The last sign-in was refused (wrong name or password): its line stays on the row until the next sign-in attempt,
    /// a sign-out or Off (`stop`), and the shelf says the sign-in failed instead of "more tomorrow" for the guest's day that runs meanwhile (01.12.2026: a typo
    /// in the name left the RG Rotate on the guest's brake, and the row's refusal was overwritten by "That's all for
    /// today", so it looked like the account's limit).
    sign_in_refused: bool,
}

impl ScreenScraperUi {
    pub(crate) fn new(on: bool, show: screenscraper::Show) -> ScreenScraperUi {
        let mut ui = ScreenScraperUi { row: RowState { on, show, ..RowState::default() }, ..ScreenScraperUi::default() };
        // Snapshots and tests (`POCKETUI_MOCK`, nothing is sent): the shelf's line as a run shows it,
        // `POCKETUI_SCREENSCRAPER_NOTE=spines:<done>:<total>` or `tomorrow`.
        if std::env::var_os("POCKETUI_MOCK").is_some() {
            let note = std::env::var("POCKETUI_SCREENSCRAPER_NOTE").unwrap_or_default();
            let mut parts = note.split(':');
            match (parts.next(), parts.next().and_then(|n| n.parse().ok()), parts.next().and_then(|n| n.parse().ok())) {
                (Some("spines"), Some(done), Some(total)) => {
                    ui.running = true;
                    ui.spines = Some((done, total));
                }
                (Some("tomorrow"), _, _) => ui.resting = true,
                _ => {}
            }
        }
        ui
    }

    /// Off (ScreenScraper or Pictures), a sign-in or a sign-out: whatever was under way speaks for nobody now, and a
    /// refused sign-in is over too. Off and On again is the way back to guest mode (after a refusal X
    /// only offers Sign in, and the shelf said "sign-in failed" until a restart). Whether a refusal ended.
    fn stop(&mut self) -> bool {
        self.cancel.store(true, Ordering::Relaxed);
        // Whatever was on its way (a run's progress and end, a sign-in's answer) speaks for nobody now: a sign-in that
        // succeeds after Off is not kept.
        self.generation += 1;
        self.spines = None;
        self.resting = false;
        self.stopped = false;
        self.pending_rerun = false;
        self.row.progress = None;
        let refused = std::mem::take(&mut self.sign_in_refused);
        if refused {
            self.row.line = None;
            self.row.alert = false;
        }
        refused
    }

    /// Discard work from the previous account before showing the new quota.
    pub(crate) fn account_changed(&mut self, user: Option<String>, today: (u32, u32)) {
        self.stop();
        self.row.user = user;
        self.row.line = None;
        self.row.today = today;
        self.row.alert = false;
    }

    fn sign_out(&mut self, data: &std::path::Path) -> bool {
        if !screenscraper::forget_login(data) {
            return false;
        }
        self.account_changed(None, (0, 0));
        true
    }

    /// Queue one follow-up run when a new trigger arrives while a worker is still active.
    fn queue_rerun_if_running(&mut self, art_off: bool) -> bool {
        if !self.running {
            return false;
        }
        if self.row.on && !art_off {
            self.pending_rerun = true;
        }
        true
    }

    /// Consume a queued rerun when the previous worker reports `Done`.
    fn take_pending_rerun(&mut self, art_off: bool) -> bool {
        std::mem::take(&mut self.pending_rerun) && self.row.on && !art_off
    }

    /// The run found no card to keep its pictures on. The row says what it said before, and a run that was still to go on
    /// is, after the next game or update.
    fn card_out(&mut self, generation: u64, due: bool) {
        self.running = false;
        self.stopped |= due && generation == self.generation;
    }

    /// The shelf's line as it stands (`App::screenscraper_shelf_note`), `art_off`: Pictures Off.
    fn shelf_note(&self, art_off: bool) -> Option<String> {
        shelf_line(self.row.on && !art_off, self.running, self.spines, self.resting, self.sign_in_refused)
    }

    /// Publish the first spine immediately, then group new pictures while the pass is running.
    fn spine_refresh_due(&mut self, pictures: usize, pass_done: bool, now: Instant) -> bool {
        if pictures == 0 || self.spine_refresh.is_some_and(|(when, saved)| {
            pictures <= saved || (!pass_done && now.duration_since(when) < Duration::from_secs(10))
        }) {
            return false;
        }
        self.spine_refresh = Some((now, pictures));
        true
    }
}

/// The shelf's line (`App::screenscraper_shelf_note`): `on` (ScreenScraper and Pictures), a run going, its spines' count once one
/// came in, the day ended.
fn shelf_line(on: bool, running: bool, spines: Option<(usize, usize)>, resting: bool, sign_in_refused: bool) -> Option<String> {
    if !on {
        return None;
    }
    match spines {
        Some((done, total)) if running && total > 0 => Some(format!("Getting spines {done} of {total}")),
        // A refused sign-in is the reason, not the day: the shelf says so (the row says what to check) until the next try.
        _ if sign_in_refused && !running => Some("ScreenScraper: sign-in failed".to_string()),
        _ if resting && !running => Some("Spines: more tomorrow".to_string()),
        _ => None,
    }
}

/// What must hold for a run to start.
#[derive(Clone, Copy, Debug)]
struct RunGate {
    /// ScreenScraper is On.
    on: bool,
    /// Pictures are Off.
    art_off: bool,
    playing: bool,
    /// A game or an update has the card (`background_io::paused`).
    paused: bool,
    online: bool,
}

impl RunGate {
    fn open(self) -> bool {
        self.on && !self.art_off && !self.playing && !self.paused && self.online
    }
}

/// The first thing on the run's thread, never on the UI's: is there a card to keep the pictures on? The run goes on with its
/// claim, or says that there is none, with the claim free by then.
fn card_there(claim: pocket_ui::covers::Claim, data_dir: &Path, generation: u64, due: bool, send: &dyn Fn(ScreenScraperEvent)) -> Option<pocket_ui::covers::Claim> {
    if pocket_ui::media_place::writable(data_dir) {
        return Some(claim);
    }
    drop(claim);
    send(ScreenScraperEvent::CardOut { generation, due });
    None
}

/// The consoles whose logos a run looks for: every system on the shelf by the name it is shown under, each once.
fn logo_keys<'a>(gate: RunGate, show: screenscraper::Show, kids: bool, systems: impl Iterator<Item = &'a str>) -> VecDeque<String> {
    let mut keys = VecDeque::new();
    if !gate.open() || !show.spines || kids {
        return keys;
    }
    for system in systems {
        let shown = pocket_ui::region_pairs::current(system).map_or(system, |n| n.id);
        if let Some(key) = system_spine::key(shown).filter(|k| !keys.contains(k)) {
            keys.push_back(key);
        }
    }
    keys
}

/// Whether logos may still be asked for, looked at before every request of theirs: not once Kids Mode is on or Wi-Fi is
/// gone. The page with the switch can't reach a run on its thread, so the mode's own file says it: it is written before
/// the mode begins (`app_kids`); `kids_began` is what the run's events saw.
fn logos_may_go(data_dir: &Path, kids_began: &AtomicBool, online: &dyn Fn() -> bool) -> bool {
    !kids_began.load(Ordering::Relaxed) && online() && !pocket_ui::kids::Config::load(data_dir).on
}

/// Looks for the logos of `keys`, taking each off the list that was looked for or never can be. While no answer has said
/// the day's limit, or once `stop` says so, the rest stays on it for a second look. The first connection that fails ends it
/// for this run: `wifi::ip` is some seconds behind, and each further try would count for the day. How many came, and what ScreenScraper
/// refused.
fn fetch_logos(client: &mut screenscraper::Client, data_dir: &Path, keys: &mut VecDeque<String>, stop: &(dyn Fn() -> bool + Sync), came: &mut dyn FnMut()) -> (usize, Option<Refusal>) {
    let mut saved = 0;
    while let Some(key) = keys.front().filter(|_| !stop()) {
        match client.download_system_spine(data_dir, key, system_spine::Limits::Main, stop) {
            Ok(SystemSpineFetch::LimitUnknown) => break,
            Ok(SystemSpineFetch::Skipped) if stop() => break,
            Ok(SystemSpineFetch::Unreachable) => {
                keys.clear();
                break;
            }
            Ok(SystemSpineFetch::Saved) => {
                saved += 1;
                came();
            }
            Ok(SystemSpineFetch::Present | SystemSpineFetch::Missing | SystemSpineFetch::Unsupported | SystemSpineFetch::Skipped) => {}
            Err(why) => return (saved, Some(why)),
        }
        keys.pop_front();
    }
    (saved, None)
}

/// What a run looks for.
struct Wanted {
    games: Vec<(String, PathBuf)>,
    logos: VecDeque<String>,
    show: screenscraper::Show,
    gamelist: Arc<pocket_ui::gamelist::Index>,
}

/// A run's requests, one after the other: the consoles' logos, then the games' passes ([`PASSES`]). What ScreenScraper
/// refuses ends all of it, whichever was asked for. `logo_stop` ends the logos alone. How many pictures came, how many
/// games a guest's brake held back, and how it ended.
fn fetch_all(client: &mut screenscraper::Client, data_dir: &Path, wanted: Wanted, generation: u64, stop: &(dyn Fn() -> bool + Sync), logo_stop: &(dyn Fn() -> bool + Sync), send: &dyn Fn(ScreenScraperEvent)) -> (usize, usize, Ended) {
    let Wanted { games, mut logos, show, gamelist } = wanted;
    let (mut pictures, mut held) = (0, 0);
    let mut get_logos = |client: &mut screenscraper::Client| {
        let tell = || send(ScreenScraperEvent::Logos { generation });
        let (mut told, mut waiting): (Option<Instant>, bool) = (None, false);
        let mut came = || {
            waiting = told.is_some_and(|t| t.elapsed() < Duration::from_secs(10));
            if !waiting {
                tell();
                told = Some(Instant::now());
            }
        };
        let mut got = (0, None);
        pocket_ui::background_io::job(|| got = fetch_logos(client, data_dir, &mut logos, &|| stop() || logo_stop(), &mut came));
        if waiting {
            tell();
        }
        got
    };
    for (pass, want) in PASSES.into_iter().enumerate() {
        // Before the first pass, and after it those the day's limit wasn't known for: the spines' answers said it.
        if pass < 2 {
            let (came, refused) = get_logos(client);
            pictures += came;
            if let Some(why) = refused {
                return (pictures, held, Ended::Refused(why));
            }
        }
        // What the player switched off is not downloaded (the rows under ScreenScraper).
        let want: Vec<Face> = want.iter().copied().filter(|f| show.fetches(*f)).collect();
        if want.is_empty() {
            continue;
        }
        let want = &want[..];
        let prior_found = pictures;
        let progress = |p: screenscraper::Progress| {
            send(ScreenScraperEvent::Progress { pass, done: p.done, total: p.total, pictures: p.pictures, total_found: prior_found + p.pictures, generation });
        };
        let mut run = None;
        let completed = pocket_ui::background_io::job(|| {
            let games = screenscraper::games_for_pass(&games, want, &gamelist);
            run = Some(screenscraper::run_until(client, data_dir, &games, want, &progress, stop));
        }).is_some();
        // A game can interrupt the job after it saved pictures. Publish those at the end too.
        let mut ended = Ended::Done;
        if let Some(run) = run {
            pictures += run.pictures;
            held = held.max(run.held);
            ended = run.ended;
        }
        if !completed {
            ended = Ended::Stopped;
        }
        if ended != Ended::Done {
            return (pictures, held, ended);
        }
    }
    (pictures, held, Ended::Done)
}

/// Whether a run that ended goes on later from its index: stopped by a game or an update, not by Off, a sign-in or
/// out (those change `generation`, so the end is not `current`).
fn goes_on_later(ended: Ended, current: bool) -> bool {
    current && ended == Ended::Stopped
}

/// The row's line after a run: a refused sign-in's line stays (the guest's run meanwhile is not the news), else the run's.
fn row_line_after_run(sign_in_refused: bool, pictures: usize, ended: Ended) -> Option<String> {
    if sign_in_refused {
        return Some(Refusal::LoginRefused.message().to_string());
    }
    ended_line(pictures, ended)
}

/// The row's line for a run that ended.
fn ended_line(pictures: usize, ended: Ended) -> Option<String> {
    match ended {
        Ended::Refused(why) => Some(why.message().to_string()),
        // A game started: the run goes on after it, nothing to say.
        Ended::Stopped => None,
        Ended::Done if pictures == 1 => Some("1 new picture.".to_string()),
        Ended::Done if pictures > 0 => Some(format!("{pictures} new pictures.")),
        Ended::Done => Some("Nothing new to download.".to_string()),
    }
}

impl App {
    /// The row as the page shows it: the run's state, and the account kept on the card.
    pub(crate) fn screenscraper_row_state(&self) -> RowState {
        let mut row = self.screenscraper.row.clone();
        if row.user.is_none() && screenscraper::shown() {
            row.user = screenscraper::login(&self.data_dir).map(|l| l.user.clone());
        }
        row
    }

    /// The page, while it is open, shows the row as it is now.
    pub(crate) fn screenscraper_show(&mut self) {
        let row = self.screenscraper.row.clone();
        if let Some(setup) = self.setup.as_mut() {
            setup.set_screenscraper(row);
        }
        self.request_redraw();
    }

    /// The row was switched (Settings): kept; On starts a run, Off stops one after the picture it is on.
    pub(crate) fn screenscraper_switched(&mut self, on: bool) {
        self.web_screenscraper_changed(on);
        self.screenscraper.row.on = on;
        self.save_settings();
        if on {
            self.auto_screenscraper("switched on");
        } else {
            self.screenscraper_stop();
        }
    }

    /// The rows under ScreenScraper changed (Real spines, labels, box backs): at once, without a restart, the shelf and the
    /// open box show what they say (`covers_changed` makes the spines, labels and the box's back again); what is
    /// switched off is not fetched by the next run, and a row switched on brings its pictures with the next run.
    pub(crate) fn screenscraper_pictures_switched(&mut self, show: screenscraper::Show) {
        let before = self.screenscraper.row.show;
        self.screenscraper.row.show = show;
        self.save_settings();
        // Only Real manuals changed: kept, nothing else to do. The Details row follows when a card opens next; no
        // picture is made again and no run is started.
        if !pictures_differ(before, show) {
            return;
        }
        self.covers.clear();
        self.pictures_changed();
        self.cabinet.covers_changed();
        self.look_previews = None;
        if self.screenscraper.running && self.screenscraper.row.on {
            self.screenscraper_stop();
        }
        self.auto_screenscraper("pictures shown changed");
    }

    /// Whether ScreenScraper's `face` is shown now: its row On (Real spines, labels, box backs). Off shows exactly what
    /// pocket-ui draws without it, also for pictures already on the card (owner 26.11.2026). ScreenScraper itself Off
    /// only sends nothing: what it brought stays shown.
    pub(crate) fn screenscraper_shows(&self, face: Face) -> bool {
        self.screenscraper.row.show.fetches(face)
    }

    /// Off (ScreenScraper or Pictures), a sign-in or a sign-out: the running run gives up the request it is on, and the
    /// shelf goes back to exactly what it shows without ScreenScraper.
    pub(crate) fn screenscraper_stop(&mut self) {
        // The open page's row loses the refusal at once too (offline, no run's event would refresh it).
        if self.screenscraper.stop() {
            self.screenscraper_show();
        }
    }

    /// The small line on the shelf while ScreenScraper works, where the quiet dot is otherwise:
    /// the spines' count while they come, "Spines: more tomorrow" when the day's limit paused it. None while it is off or idle:
    /// the shelf is then exactly as without it.
    pub(crate) fn screenscraper_shelf_note(&self) -> Option<String> {
        self.screenscraper.shelf_note(self.art_off)
    }

    /// A run that a game or an update stopped goes on (`auto_screenscraper` checks the rest: no game, the card free,
    /// online). Called when an update on the card is over (`resume_shelf_after_update`) and when the run's end comes in.
    pub(crate) fn screenscraper_resume(&mut self, why: &str) {
        // Not in the moment before the restart after an install either, nor ahead of the checksums: Identify's end starts
        // the covers' run, and that one's end ScreenScraper's (a run started now would hold `covers::claim` against it).
        if self.screenscraper.stopped && !self.screenscraper.running && self.updates.restart_at.is_none() && !self.identify.busy() {
            self.auto_screenscraper(why);
        }
    }

    /// The run of pictures from ScreenScraper, when it may run (module docs).
    pub(crate) fn auto_screenscraper(&mut self, why: &str) {
        if !self.screenscraper.row.on || self.art_off || !screenscraper::available() {
            return;
        }
        if self.screenscraper.queue_rerun_if_running(self.art_off) {
            return;
        }
        let gate = RunGate {
            on: self.screenscraper.row.on,
            art_off: self.art_off,
            playing: self.running.is_some(),
            paused: pocket_ui::background_io::paused(),
            online: pocket_ui::wifi::ip().is_some(),
        };
        // A game or an update has the card: after it (`screenscraper_resume`).
        if gate.playing || gate.paused {
            self.screenscraper.stopped = true;
        }
        if !gate.open() {
            return;
        }
        let Some(dev) = screenscraper::dev() else { return };
        if self.covers_wait_for_gamelists() {
            return;
        }
        // The covers' run looks through the card without `covers::claim`; its end starts this one.
        if self.cover_run.running() {
            self.screenscraper.stopped = true;
            return;
        }
        // Not the RomM games that aren't on the card while their box art waits for their card (`App::art_games`).
        let mut games = self.art_games();
        let logos = logo_keys(gate, self.screenscraper.row.show, self.kids_live(), self.systems.iter().filter(|s| !s.games.is_empty()).map(|s| s.name.as_str()));
        if games.is_empty() && logos.is_empty() {
            return;
        }
        let Some(claim) = pocket_ui::covers::claim() else { return };
        println!("screenscraper ({why}): {} games", games.len());
        self.screenscraper.running = true;
        let due = std::mem::take(&mut self.screenscraper.stopped);
        self.screenscraper.spine_refresh = None;
        self.screenscraper.cancel = Arc::default();
        self.screenscraper.kids_began = Arc::default();
        let kids_began = self.screenscraper.kids_began.clone();
        let (proxy, data_dir, cancel, generation, show) = (self.proxy.clone(), self.data_dir.clone(), self.screenscraper.cancel.clone(), self.screenscraper.generation, self.screenscraper.row.show);
        let gamelist = self.gamelist.index.clone();
        let names = self.identify.names.clone();
        std::thread::spawn(move || {
            pocket_ui::web::lower_priority();
            let send = |e| {
                let _ = proxy.send_event(UserEvent::ScreenScraper(e));
            };
            let Some(claim) = card_there(claim, &data_dir, generation, due, &send) else { return };
            screenscraper::prioritize_recognized(&mut games, &names, &pocket_ui::disc_serial::Cache::load(&data_dir));
            let net = pocket_ui::romm_net::system();
            let clock = screenscraper::RealClock::new();
            let login = screenscraper::login(&data_dir);
            let user = login.as_ref().map(|l| l.user.clone()).unwrap_or_default();
            let Some(mut client) = screenscraper::Client::new(net.as_ref(), &clock, screenscraper::API, dev, login) else { return };
            // The first stop's reason, read when it is seen (later a game may hold the card for another reason).
            let why = std::sync::OnceLock::new();
            let stop = || {
                let reason = if cancel.load(Ordering::Relaxed) {
                    Some("switched off or signed in again")
                } else if pocket_ui::background_io::cancelled() {
                    Some(pocket_ui::background_io::why_stopped())
                } else {
                    (!pocket_ui::media_place::writable(&data_dir)).then_some("the artwork's card is not there")
                };
                if let Some(reason) = reason {
                    let _ = why.set(reason);
                }
                reason.is_some()
            };
            let logo_stop = || !logos_may_go(&data_dir, &kids_began, &|| pocket_ui::wifi::ip().is_some());
            let (pictures, held, ended) = fetch_all(&mut client, &data_dir, Wanted { games, logos, show, gamelist }, generation, &stop, &logo_stop, &send);
            // A job that never started (`background_io::job`) did not ask `stop`: what holds the card now.
            let why = (ended == Ended::Stopped).then(|| why.get().copied().unwrap_or_else(pocket_ui::background_io::why_stopped));
            // The day's count as the limits use it (the server's own `requeststoday` lags behind the pictures).
            let today = client.day_count();
            // Free before the end is told: the end may start the run again at once (`screenscraper_resume`).
            drop(claim);
            let _ = proxy.send_event(UserEvent::ScreenScraper(ScreenScraperEvent::Done { pictures, held, ended, today, user, generation, why }));
        });
    }

    /// The name and password typed under Sign in: checked once, kept when ScreenScraper takes them.
    pub(crate) fn screenscraper_sign_in(&mut self, user: String, password: String) {
        // Off means no request at all, and without Wi-Fi there is no one to ask (nothing is kept then).
        if !self.screenscraper.row.on || pocket_ui::wifi::ip().is_none() {
            self.screenscraper.row.line = Some("Needs Wi-Fi".to_string()).filter(|_| self.screenscraper.row.on);
            return;
        }
        // One request at a time: the running run stops first (`screenscraper::LANE` keeps them apart anyway).
        self.screenscraper_stop();
        self.screenscraper.generation += 1;
        self.screenscraper.cancel = Arc::default();
        let (proxy, data_dir, cancel, generation) = (self.proxy.clone(), self.data_dir.clone(), self.screenscraper.cancel.clone(), self.screenscraper.generation);
        self.screenscraper.row.line = Some("Signing in…".to_string());
        // A new try: the last refusal is no longer the news.
        self.screenscraper.sign_in_refused = false;
        // The open page says so too (the stop above may have shown it the row without the refusal).
        self.screenscraper_show();
        std::thread::spawn(move || {
            let login = screenscraper::Login { user, password };
            let stop = || cancel.load(Ordering::Relaxed);
            let answer = screenscraper::verify_login(&data_dir, &login, &stop);
            let _ = proxy.send_event(UserEvent::ScreenScraper(ScreenScraperEvent::SignedIn { answer, login, generation }));
        });
    }

    /// X on the row of a signed-in account: the login goes, the pictures stay.
    pub(crate) fn screenscraper_sign_out(&mut self) {
        if self.screenscraper.sign_out(&self.data_dir) {
            self.screenscraper_show();
        } else {
            pocket_ui::ui_sound::refuse();
            self.toast = Some((pocket_ui::i18n::tr("Could not save the account change."), Instant::now()));
            self.toast_over_page = true;
            self.request_redraw();
        }
    }

    pub(crate) fn screenscraper_event(&mut self, e: ScreenScraperEvent) {
        self.screenscraper.kids_began.fetch_or(self.kids_live(), Ordering::Relaxed);
        match e {
            ScreenScraperEvent::Logos { generation } => {
                if generation == self.screenscraper.generation {
                    self.cabinet.spines_changed();
                    self.request_redraw();
                }
                return;
            }
            ScreenScraperEvent::Progress { generation, .. } if generation != self.screenscraper.generation => {}
            ScreenScraperEvent::SignedIn { generation, .. } if generation != self.screenscraper.generation => {}
            ScreenScraperEvent::Progress { pass, done, total, pictures, total_found, .. } => {
                self.screenscraper.row.line = Some(format!("Looking up {done} of {total} games…"));
                self.screenscraper.row.progress = (total > 0).then_some(screenscraper::LiveProgress { done, total, found: total_found });
                self.screenscraper.row.alert = false;
                // Only once a spine came in: offline (Android's Wi-Fi check can't tell) the run ends without any, and
                // the shelf never showed a line for it.
                self.screenscraper.spines = (pass == 0 && (pictures > 0 || self.screenscraper.spines.is_some())).then_some((done, total));
                if pass == 0 && self.screenscraper.spine_refresh_due(pictures, done == total, Instant::now()) {
                    self.cabinet.spines_changed();
                }
            }
            ScreenScraperEvent::Done { pictures, held, ended, today, user, generation, why } => {
                match why {
                    Some(why) => println!("screenscraper: {pictures} pictures, {ended:?} ({why})"),
                    None => println!("screenscraper: {pictures} pictures, {ended:?}"),
                }
                // The index may list new manuals: read again when a card opens (`app_manual`).
                self.game_manuals_index_changed();
                self.screenscraper.running = false;
                self.screenscraper.spines = None;
                let current = generation == self.screenscraper.generation;
                self.screenscraper.resting = current && (held > 0 || matches!(ended, Ended::Refused(r) if r.for_today()));
                if current {
                    // A refused sign-in keeps its line: the guest's run that follows is not what the player needs to read.
                    self.screenscraper.row.line = row_line_after_run(self.screenscraper.sign_in_refused, pictures, ended);
                    self.screenscraper.row.progress = None;
                    self.screenscraper.row.alert = self.screenscraper.sign_in_refused || matches!(ended, Ended::Refused(_));
                    if today.1 > 0 {
                        self.screenscraper.row.today = today;
                    }
                    if !user.is_empty() {
                        self.screenscraper.row.user = Some(user);
                    }
                }
                // Stopped for a game or an update: on again from its index once the card is free. When this end comes
                // after the update already let go (`resume_shelf_after_update` found the run still going), now.
                self.screenscraper.stopped = goes_on_later(ended, current);
                if self.screenscraper.take_pending_rerun(self.art_off) {
                    self.screenscraper.stopped = true;
                    self.auto_screenscraper("pending rerun");
                } else {
                    self.screenscraper_resume("after a stop");
                }
                if pictures > 0 {
                    // The new spines, backs and box art show at once.
                    self.covers.clear();
                    self.pictures_changed();
                    self.cabinet.covers_changed();
                    self.look_previews = None;
                }
            }
            ScreenScraperEvent::CardOut { generation, due } => {
                println!("screenscraper: the artwork's card is not there");
                self.screenscraper.card_out(generation, due);
                if self.screenscraper.take_pending_rerun(self.art_off) {
                    self.auto_screenscraper("pending rerun");
                }
                return;
            }
            ScreenScraperEvent::SignedIn { answer: Ok((q, today)), login, .. } => {
                // Kept now, on the newest sign-in only: a refused or unanswered one is never kept.
                // The name, never the password.
                println!("screenscraper: sign-in as {} accepted", login.user.trim());
                self.screenscraper.sign_in_refused = false;
                if screenscraper::save_login(&self.data_dir, &login).is_err() {
                    self.screenscraper.row.user = None;
                    self.screenscraper.row.line = Some(Refusal::Unreachable.message().to_string());
                    self.screenscraper.row.alert = true;
                } else {
                    let name = if q.user.is_empty() { login.user.clone() } else { q.user };
                    self.screenscraper.account_changed(Some(name), today);
                    self.auto_screenscraper("signed in");
                }
            }
            ScreenScraperEvent::Facts { path, facts } => {
                self.screenscraper_fill_card(&path, &facts);
                return;
            }
            ScreenScraperEvent::SignedIn { answer: Err(why), login, .. } => {
                let why = why.unwrap_or(Refusal::Unreachable);
                // The name and the reason, never the password.
                println!("screenscraper: sign-in as {} not kept ({})", login.user.trim(), why.code());
                self.screenscraper.sign_in_refused = why == Refusal::LoginRefused;
                self.screenscraper.row.user = None;
                self.screenscraper.row.line = Some(why.message().to_string());
                self.screenscraper.row.progress = None;
                self.screenscraper.row.alert = true;
            }
        }
        self.screenscraper_show();
    }

    /// The card of `rom` opened: its ScreenScraper facts are read on a thread and fill in what the card lacks
    /// (`screenscraper_facts::fill_card`). What was kept shows whether ScreenScraper is On or Off, as the spines do
    /// (decided 26.11.2026: Off sends nothing, what came stays); a game never looked up has no file and its card is as
    /// without ScreenScraper. Snapshots (`cabinet.inline`) read them at once.
    pub(crate) fn screenscraper_card_facts(&mut self, system: &str, rom: &std::path::Path) {
        let (data_dir, system, rom) = (self.data_dir.clone(), system.to_string(), rom.to_path_buf());
        if self.cabinet.inline {
            if let Some(facts) = pocket_ui::screenscraper_facts::load(&data_dir, &system, &rom) {
                self.screenscraper_fill_card(&rom, &facts);
            }
            return;
        }
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            if let Some(facts) = pocket_ui::screenscraper_facts::load(&data_dir, &system, &rom) {
                let _ = proxy.send_event(UserEvent::ScreenScraper(ScreenScraperEvent::Facts { path: rom, facts: Box::new(facts) }));
            }
        });
    }

    fn screenscraper_fill_card(&mut self, rom: &std::path::Path, facts: &pocket_ui::screenscraper_facts::Facts) {
        let Some(open) = self.card.as_mut().filter(|o| o.path == rom) else { return };
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        if pocket_ui::screenscraper_facts::fill_card(&mut open.card.data, facts, pocket_ui::i18n::current().code(), stem, &open.source_facts) {
            open.card.data.leave_out_unsayable();
            self.request_redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_sign_out_keeps_the_account_and_quota_visible() {
        let dir = tempfile::tempdir().unwrap();
        let login = dir.path().join("screenscraper/login");
        std::fs::create_dir_all(&login).unwrap();
        let mut ui = ScreenScraperUi::default();
        ui.account_changed(Some("Player".into()), (3, 500));
        assert!(!ui.sign_out(dir.path()));
        assert_eq!(ui.row.user.as_deref(), Some("Player"));
        assert_eq!(ui.row.today, (3, 500));
        std::fs::remove_dir(&login).unwrap();
        std::fs::write(&login, "Player\nexample\n").unwrap();
        assert!(ui.sign_out(dir.path()));
        assert!(ui.row.user.is_none() && !login.exists());
        assert_eq!(ui.row.today, (0, 0));
    }

    #[test]
    fn a_run_ends_with_a_line_the_player_reads() {
        assert_eq!(ended_line(0, Ended::Done).as_deref(), Some("Nothing new to download."));
        assert_eq!(ended_line(1, Ended::Done).as_deref(), Some("1 new picture."));
        assert_eq!(ended_line(42, Ended::Done).as_deref(), Some("42 new pictures."));
        assert_eq!(ended_line(3, Ended::Refused(Refusal::QuotaToday)).as_deref(), Some(Refusal::QuotaToday.message()));
        assert_eq!(ended_line(3, Ended::Stopped), None, "a game stopped it: it goes on later, nothing to say");
    }

    /// A run stopped by an update look came back only once the library was read again. A run that a
    /// game or an update stopped goes on; one ended by Off or a sign-in (no longer `current`), done or refused does not.
    #[test]
    fn a_run_stopped_for_a_game_or_an_update_goes_on_later() {
        assert!(goes_on_later(Ended::Stopped, true));
        assert!(!goes_on_later(Ended::Stopped, false), "Off, signed in or out meanwhile");
        assert!(!goes_on_later(Ended::Done, true));
        assert!(!goes_on_later(Ended::Refused(Refusal::QuotaToday), true));
    }

    /// Off or offline the shelf is today's, no line; a line only once spines really come, and
    /// "Spines: more tomorrow" after the day's share. Android's Wi-Fi check says online even offline: a run there
    /// that gets nothing never shows the count (`Progress` keeps it back until a picture is saved).
    #[test]
    fn the_shelf_line_shows_only_while_spines_come_or_the_day_is_over() {
        assert_eq!(shelf_line(true, true, Some((34, 120)), false, false).as_deref(), Some("Getting spines 34 of 120"));
        assert_eq!(shelf_line(true, false, None, true, false).as_deref(), Some("Spines: more tomorrow"));
        assert_eq!(shelf_line(false, true, Some((34, 120)), false, false), None, "off: nothing");
        assert_eq!(shelf_line(false, false, None, true, false), None, "off: nothing, even after the day ended");
        assert_eq!(shelf_line(true, true, None, false, false), None, "running, nothing in yet (offline): nothing");
        assert_eq!(shelf_line(true, false, None, false, false), None, "idle: nothing");
        assert_eq!(shelf_line(true, true, Some((0, 0)), false, false), None, "no games: nothing");
    }

    /// 01.12.2026, RG Rotate: a typo in the account's name was refused, the runs went on as a guest and ended on the
    /// guest's brake. The shelf said "Spines: more tomorrow" and the row "That's all for today": it looked like the
    /// account's limit. A refused sign-in is the news until the next sign-in attempt or sign-out.
    #[test]
    fn a_refused_sign_in_stays_the_rows_line_and_the_shelf_promises_no_tomorrow() {
        let login = Some(Refusal::LoginRefused.message().to_string());
        assert_eq!(row_line_after_run(true, 3, Ended::Refused(Refusal::DayDone)), login, "the guest's day does not hide the refusal");
        assert_eq!(row_line_after_run(true, 0, Ended::Done), login);
        assert_eq!(row_line_after_run(false, 0, Ended::Refused(Refusal::DayDone)), Some(Refusal::DayDone.message().to_string()), "no refusal: the run's line");
        assert_eq!(row_line_after_run(false, 2, Ended::Done).as_deref(), Some("2 new pictures."));
        assert_eq!(shelf_line(true, false, None, true, true).as_deref(), Some("ScreenScraper: sign-in failed"), "the day ended for the guest, but the sign-in is the reason");
        assert_eq!(shelf_line(true, false, None, false, true).as_deref(), Some("ScreenScraper: sign-in failed"), "idle after the refusal: said too");
        assert_eq!(shelf_line(false, false, None, true, true), None, "off: nothing");
        assert_eq!(shelf_line(true, true, Some((3, 102)), false, true).as_deref(), Some("Getting spines 3 of 102"), "the guest's spines still show while they come");
    }

    /// After a refused sign-in the shelf said "ScreenScraper: sign-in failed" and the row kept the refusal
    /// until a restart. X on the row only offers Sign in then (no account kept), and Off and On again kept it too. Missed
    /// before: the refusal test checked the lines, never a way out. Off now ends it: On again is guest mode, nothing said.
    #[test]
    fn off_after_a_refused_sign_in_is_guest_mode_again() {
        let refusal = Some(Refusal::LoginRefused.message().to_string());
        let mut ui = ScreenScraperUi { sign_in_refused: true, ..ScreenScraperUi::new(true, screenscraper::Show::default()) };
        ui.row.line = refusal.clone();
        assert_eq!(ui.shelf_note(false).as_deref(), Some("ScreenScraper: sign-in failed"));
        // Off, then On again.
        ui.row.on = false;
        assert!(ui.stop(), "a refusal ended: the open page is told");
        ui.row.on = true;
        assert_eq!(ui.shelf_note(false), None, "guest mode: the shelf says nothing");
        assert_eq!(ui.row.line, None, "the row's refusal is gone too");
        assert_eq!(row_line_after_run(ui.sign_in_refused, 2, Ended::Done).as_deref(), Some("2 new pictures."), "the guest's run speaks for itself");
        // Off without a refusal leaves the row's last line (a run's) as it was.
        let mut ui = ScreenScraperUi::new(true, screenscraper::Show::default());
        ui.row.line = Some("2 new pictures.".to_string());
        assert!(!ui.stop());
        assert_eq!(ui.row.line.as_deref(), Some("2 new pictures."));
    }

    #[test]
    fn the_first_spine_refreshes_the_shelf_before_the_run_finishes() {
        let mut ui = ScreenScraperUi { running: true, ..ScreenScraperUi::default() };
        let start = Instant::now();
        assert!(!ui.spine_refresh_due(0, false, start));
        assert!(ui.spine_refresh_due(1, false, start), "the first picture is visible during the run");
        assert!(!ui.spine_refresh_due(2, false, start + Duration::from_secs(1)));
        assert!(ui.spine_refresh_due(3, false, start + Duration::from_secs(10)), "refresh the group of new pictures");
        assert!(!ui.spine_refresh_due(3, false, start + Duration::from_secs(11)), "no new picture to show");
        assert!(ui.spine_refresh_due(4, true, start + Duration::from_secs(12)), "publish the remaining pictures at pass end");
    }

    /// A made-up ScreenScraper: every console has a logo in the world's region, no game is known; every request is noted.
    #[derive(Default)]
    struct Server {
        asked: std::sync::Mutex<Vec<String>>,
        /// It has no logo.
        none: bool,
        /// Every request is answered with this status.
        status: Option<u16>,
        /// No picture gets through, though the handheld still takes itself for online.
        cut_off: bool,
        /// What happens on the handheld while the first request is on its way.
        meanwhile: Option<Box<dyn Fn() + Send + Sync>>,
    }

    impl Server {
        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }

        /// The endpoint and, for a logo, the console.
        fn note(&self, url: &str) {
            let (endpoint, query) = url.rsplit_once('/').unwrap().1.split_once('?').unwrap();
            let of = |k: &str| query.split('&').filter_map(|kv| kv.split_once('=')).find(|(name, _)| *name == k).map(|(_, v)| v.to_string());
            let what: Vec<String> = [Some(endpoint.to_string()), of("systemeid").filter(|_| endpoint == "mediaSysteme.php")].into_iter().flatten().collect();
            let mut asked = self.asked.lock().unwrap();
            asked.push(what.join(" "));
            if let Some(f) = self.meanwhile.as_ref().filter(|_| asked.len() == 1) {
                f();
            }
        }
    }

    impl pocket_ui::romm_net::Net for Server {
        fn call(&self, _: &str, url: &str, _: Option<&str>, _: Option<&str>) -> pocket_ui::romm_net::Answer {
            self.note(url);
            pocket_ui::romm_net::Answer { status: self.status.unwrap_or(404), body: Vec::new() }
        }

        fn fetch(&self, url: &str, _: &str, part: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> pocket_ui::romm::Fetched {
            self.note(url);
            if self.cut_off {
                return pocket_ui::romm::Fetched::Unreachable;
            }
            if let Some(status) = self.status {
                return pocket_ui::romm::Fetched::Status(status);
            }
            if self.none {
                std::fs::write(part, "NOMEDIA").unwrap();
                return pocket_ui::romm::Fetched::Done;
            }
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, 20, 10);
            enc.set_color(png::ColorType::GrayscaleAlpha);
            enc.set_depth(png::BitDepth::Eight);
            let px: Vec<u8> = (0..200).flat_map(|i| [0, if i < 20 || i % 20 < 9 { 255 } else { 0 }]).collect();
            enc.write_header().unwrap().write_image_data(&px).unwrap();
            std::fs::write(part, out).unwrap();
            pocket_ui::romm::Fetched::Done
        }
    }

    /// Another test plays a game for a moment, which stops every request of the program.
    fn no_game_meanwhile() -> std::sync::MutexGuard<'static, ()> {
        crate::READER_GAME_TEST.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A clock whose waits are over at once.
    struct Quick;

    impl screenscraper::Clock for Quick {
        fn now(&self) -> Duration {
            Duration::ZERO
        }

        fn wait(&self, _: Duration, stop: &dyn Fn() -> bool) -> bool {
            !stop()
        }
    }

    const OPEN: RunGate = RunGate { on: true, art_off: false, playing: false, paused: false, online: true };

    fn day_known(data: &Path) {
        let day = screenscraper::french_day(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs());
        assert!(screenscraper::Ledger { day, per_day: 20_000, ko_per_day: 2_000, ..Default::default() }.save(data, "guest"));
    }

    /// One look for the logos, as the run's worker does it: what was asked for, how many came, how many still wait.
    fn look(data: &Path, server: &Server, keys: &mut VecDeque<String>, stop: &(dyn Fn() -> bool + Sync)) -> usize {
        let mut told = 0;
        let (saved, refused) = fetch_logos(&mut client(server, None), data, keys, stop, &mut || told += 1);
        assert_eq!((told, refused), (saved, None), "each one that came is told");
        saved
    }

    fn client(server: &Server, login: Option<screenscraper::Login>) -> screenscraper::Client<'_> {
        let dev = screenscraper::Dev { id: "id".into(), password: "pw".into(), softname: "test".into() };
        screenscraper::Client::new(server, &Quick, "https://api.screenscraper.test/api2", dev, login).unwrap()
    }

    /// A whole run with a game on the shelf: (pictures, how it ended).
    fn whole_run(data: &Path, server: &Server, login: Option<screenscraper::Login>, shelf: &[&str], logo_stop: &(dyn Fn() -> bool + Sync)) -> (usize, Ended) {
        let rom = data.join("A (USA).gba");
        std::fs::write(&rom, [1; 32]).unwrap();
        let show = screenscraper::Show::default();
        let wanted = Wanted { games: vec![("gba".into(), rom)], logos: logo_keys(OPEN, show, false, shelf.iter().copied()), show, gamelist: Arc::default() };
        let (pictures, _, ended) = fetch_all(&mut client(server, login), data, wanted, 1, &|| false, logo_stop, &|_| {});
        (pictures, ended)
    }

    const SHELF: [&str; 6] = ["snes", "genesis", "msx2+", "fbneo", "gba", "megadrive"];

    #[test]
    fn each_console_on_the_shelf_gets_its_logo_once_under_the_name_it_is_shown_by() {
        let _still = no_game_meanwhile();
        let dir = tempfile::tempdir().unwrap();
        day_known(dir.path());
        for (chosen, sega, nintendo) in [("genesis", "genesis", "sfc"), ("megadrive", "megadrive", "snes-us")] {
            let _names = pocket_ui::region_pairs::for_this_thread(&[("megadrive", chosen), ("snes", nintendo)], false);
            let mut keys = logo_keys(OPEN, screenscraper::Show::default(), false, SHELF.into_iter());
            assert_eq!(keys, [nintendo, sega, "msx2+", "fbneo", "gba"], "two folders of one console are one logo");
            let server = Server::default();
            let first = chosen == "genesis";
            assert_eq!(look(dir.path(), &server, &mut keys, &|| false), if first { 4 } else { 2 });
            assert!(keys.is_empty());
            // The arcade shelf keeps its name; what is on the card already is not asked for with the other names.
            let logos = ["mediaSysteme.php 4", "mediaSysteme.php 1", "mediaSysteme.php 117", "mediaSysteme.php 12"];
            assert_eq!(server.asked(), if first { &logos[..] } else { &logos[..2] });
            for key in [sega, nintendo, "msx2+", "gba"] {
                assert!(system_spine::load(dir.path(), key, true, system_spine::Limits::Main).is_some(), "{key}");
            }
        }
    }

    /// The artwork's card is out: the run's thread finds that out, asks nothing, and what was still to go on stays due.
    #[test]
    fn a_card_that_is_out_ends_the_run_before_its_first_request() {
        let dir = tempfile::tempdir().unwrap();
        let card = dir.path().join("card");
        pocket_ui::media_place::use_card(dir.path(), &card);
        for due in [true, false] {
            let mut ui = ScreenScraperUi { running: true, ..ScreenScraperUi::new(true, screenscraper::Show::default()) };
            ui.row.line = Some("3 new pictures.".into());
            let said = std::cell::RefCell::new(Vec::new());
            let claim = pocket_ui::covers::claim().expect("nothing else downloads");
            let going = card_there(claim, dir.path(), ui.generation, due, &|e| {
                assert!(!pocket_ui::covers::busy(), "free before the end is told");
                said.borrow_mut().push(e);
            });
            assert!(going.is_none());
            let Some(ScreenScraperEvent::CardOut { generation, due }) = said.into_inner().pop() else { panic!("the end is told") };
            ui.card_out(generation, due);
            assert_eq!((ui.running, ui.stopped), (false, due));
            assert_eq!(ui.row.line.as_deref(), Some("3 new pictures."), "the row keeps the last run's word");
        }
        // Signed in, out or Off meanwhile: that run is nobody's.
        let mut ui = ScreenScraperUi { running: true, generation: 1, ..Default::default() };
        ui.card_out(0, true);
        assert!(!ui.running && !ui.stopped);
        std::fs::create_dir(&card).unwrap();
        pocket_ui::media_place::recheck(dir.path());
        // Another test of this program may be moving artwork, which nothing downloads beside.
        for _ in 0..1000 {
            if pocket_ui::media_place::writable(dir.path()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let claim = pocket_ui::covers::claim().expect("nothing else downloads");
        assert!(card_there(claim, dir.path(), 0, false, &|e| panic!("{e:?}")).is_some());
        pocket_ui::media_place::use_internal(dir.path());
    }

    /// Off, Pictures Off, Real spines Off, offline, in Kids Mode, and beside a game or an update: not one request.
    #[test]
    fn no_logo_is_asked_for_when_the_player_or_the_moment_says_no() {
        let _still = no_game_meanwhile();
        let dir = tempfile::tempdir().unwrap();
        day_known(dir.path());
        let show = screenscraper::Show::default();
        let cases = [
            ("ScreenScraper off", RunGate { on: false, ..OPEN }, show, false),
            ("Pictures off", RunGate { art_off: true, ..OPEN }, show, false),
            ("a game", RunGate { playing: true, ..OPEN }, show, false),
            ("an update", RunGate { paused: true, ..OPEN }, show, false),
            ("offline", RunGate { online: false, ..OPEN }, show, false),
            ("Real spines off", OPEN, screenscraper::Show { spines: false, ..show }, false),
            ("Kids Mode", OPEN, show, true),
        ];
        let server = Server::default();
        for (why, gate, show, kids) in cases {
            let mut keys = logo_keys(gate, show, kids, SHELF.into_iter());
            assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 0, "{why}");
            assert!(server.asked().is_empty(), "{why}: {:?}", server.asked());
        }
        // Switched off, or a game started, between two logos: the one under way is the last.
        let mut keys = logo_keys(OPEN, show, false, SHELF.into_iter());
        assert_eq!(look(dir.path(), &server, &mut keys, &|| !server.asked().is_empty()), 0);
        assert_eq!(server.asked().len(), 1);
        // And with nothing in the way they come.
        let mut keys = logo_keys(OPEN, show, false, SHELF.into_iter());
        assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 4);
    }

    /// A guest's first run knows no limit yet: the logos wait for the games' answers instead of being given up.
    #[test]
    fn logos_wait_for_the_days_limit_and_come_in_the_same_run() {
        let _still = no_game_meanwhile();
        let dir = tempfile::tempdir().unwrap();
        let server = Server::default();
        let mut keys = logo_keys(OPEN, screenscraper::Show::default(), false, SHELF.into_iter());
        let all = keys.clone();
        assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 0);
        assert!(server.asked().is_empty());
        assert_eq!(keys, all, "every one still to be looked for");
        day_known(dir.path());
        assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 4);
        assert!(keys.is_empty());
    }

    /// Kids Mode switched on, or Wi-Fi gone, while a console's first region is asked for: the other regions, the coloured
    /// logo and the other consoles are not asked for any more. The games' pictures are none of its business.
    #[test]
    fn kids_mode_or_lost_wifi_ends_the_logos_between_two_regions() {
        let _still = no_game_meanwhile();
        for kids in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            day_known(dir.path());
            let (data, online) = (dir.path().to_path_buf(), Arc::new(AtomicBool::new(true)));
            let wifi = online.clone();
            let meanwhile = move || {
                if kids {
                    pocket_ui::kids::Config { on: true, ..Default::default() }.save(&data);
                } else {
                    wifi.store(false, Ordering::Relaxed);
                }
            };
            let server = Server { none: true, meanwhile: Some(Box::new(meanwhile)), ..Default::default() };
            let kids_began = AtomicBool::new(false);
            let logo_stop = || !logos_may_go(dir.path(), &kids_began, &|| online.load(Ordering::Relaxed));
            whole_run(dir.path(), &server, None, &SHELF, &logo_stop);
            let logos: Vec<String> = server.asked().into_iter().filter(|a| a.starts_with("mediaSysteme")).collect();
            assert_eq!(logos, ["mediaSysteme.php 4"], "kids: {kids}");
            assert!(server.asked().iter().any(|a| a == "jeuInfos.php"), "kids: {kids}: the games go on");
            // Over again: they are looked for.
            pocket_ui::kids::Config::default().save(dir.path());
            online.store(true, Ordering::Relaxed);
            let mut keys = logo_keys(OPEN, screenscraper::Show::default(), false, SHELF.into_iter());
            assert_eq!(look(dir.path(), &Server::default(), &mut keys, &logo_stop), 4, "kids: {kids}");
        }
    }

    /// Wi-Fi went a moment ago and the kept address doesn't know yet: one try fails, and no other region, console or second
    /// look costs the day another request. The next run gets them all.
    #[test]
    fn the_first_failed_connection_ends_the_logos_of_a_run() {
        let _still = no_game_meanwhile();
        let dir = tempfile::tempdir().unwrap();
        day_known(dir.path());
        let used = || {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
            screenscraper::Ledger::load(dir.path(), "guest", now).unwrap().requests
        };
        let server = Server { cut_off: true, ..Default::default() };
        let mut keys = logo_keys(OPEN, screenscraper::Show::default(), false, SHELF.into_iter());
        for look_again in [false, true] {
            assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 0);
            assert_eq!(server.asked(), ["mediaSysteme.php 4"], "again: {look_again}");
            assert!(used() <= 1, "{} counted", used());
        }
        let server = Server { cut_off: true, ..Default::default() };
        whole_run(dir.path(), &server, None, &SHELF, &|| false);
        assert_eq!(server.asked().iter().filter(|a| a.starts_with("mediaSysteme")).count(), 1, "{:?}", server.asked());
        let mut keys = logo_keys(OPEN, screenscraper::Show::default(), false, SHELF.into_iter());
        assert_eq!(look(dir.path(), &Server::default(), &mut keys, &|| false), 4);
    }

    /// What ScreenScraper refuses for a logo it refuses for the games: the run ends with it, and no game is asked for.
    #[test]
    fn a_refusal_of_a_logo_ends_the_whole_run() {
        let _still = no_game_meanwhile();
        let dir = tempfile::tempdir().unwrap();
        day_known(dir.path());
        let server = Server { status: Some(429), ..Default::default() };
        assert_eq!(whole_run(dir.path(), &server, None, &SHELF, &|| false), (0, Ended::Refused(Refusal::Busy)));
        assert!(server.asked().iter().all(|a| a == "mediaSysteme.php 4"), "{:?}", server.asked());
        // A login it doesn't take: seen when the account is asked for the day's limit.
        let dir = tempfile::tempdir().unwrap();
        let login = screenscraper::Login { user: "player".into(), password: "pw".into() };
        let server = Server { status: Some(403), ..Default::default() };
        assert_eq!(whole_run(dir.path(), &server, Some(login), &SHELF, &|| false), (0, Ended::Refused(Refusal::LoginRefused)));
        assert_eq!(server.asked(), ["ssuserInfos.php"]);
    }

    /// A shelf that begins with consoles no logo is ever asked for: the others still get theirs, with the day's limit known
    /// from the start and when only a game's answer says it.
    #[test]
    fn a_console_without_a_logo_of_its_own_holds_nobody_up() {
        let _still = no_game_meanwhile();
        let shelf = ["fbneo", "arcade", "ports", "gba", "snes"];
        let dir = tempfile::tempdir().unwrap();
        let mut keys = logo_keys(OPEN, screenscraper::Show::default(), false, shelf.into_iter());
        let server = Server::default();
        assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 0);
        assert_eq!(keys, ["gba", "snes"], "only those that can still come wait");
        assert!(server.asked().is_empty());
        day_known(dir.path());
        assert_eq!(look(dir.path(), &server, &mut keys, &|| false), 2);
        assert_eq!(server.asked(), ["mediaSysteme.php 12", "mediaSysteme.php 4"]);
    }

    #[test]
    fn the_spines_come_first() {
        assert_eq!(PASSES[0], &[Face::BoxSide], "the shelf shows the spines: they are fetched before anything else");
        assert!(PASSES.iter().flat_map(|p| p.iter()).filter(|f| **f == Face::Cover).count() == 1 && PASSES[2] == [Face::Cover], "box art after the box's faces: libretro's comes first");
        assert_eq!(PASSES[3], &[Face::Title, Face::Snap], "the back's pictures last, after everything the shelf and the box show");
    }

    #[test]
    fn overlapping_triggers_queue_one_rerun_after_the_active_worker_ends() {
        let mut ui = ScreenScraperUi::new(true, screenscraper::Show::default());
        ui.running = true;
        // Sign-in or toggling Real spines cancels the old worker while it is still unwinding, then requests a new run.
        ui.stop();
        assert!(ui.running, "worker still unwinding until Done arrives");
        assert!(ui.queue_rerun_if_running(false));
        assert!(ui.pending_rerun);
        // When Done arrives, the pending rerun fires once.
        ui.running = false;
        assert!(ui.take_pending_rerun(false));
        assert!(!ui.take_pending_rerun(false), "fires at most once");

        // Turning ScreenScraper Off cancels any pending rerun.
        ui.running = true;
        assert!(ui.queue_rerun_if_running(false));
        ui.row.on = false;
        ui.stop();
        ui.running = false;
        assert!(!ui.take_pending_rerun(false), "Off must not relaunch");

        // Pictures Off suppresses pending rerun.
        ui.row.on = true;
        ui.running = true;
        assert!(ui.queue_rerun_if_running(true));
        ui.running = false;
        assert!(!ui.take_pending_rerun(true));
    }
}

/// The rows that change pictures differ (spines, labels, box backs); Real manuals alone changes none.
fn pictures_differ(a: screenscraper::Show, b: screenscraper::Show) -> bool {
    (a.spines, a.labels, a.backs) != (b.spines, b.labels, b.backs)
}

#[cfg(test)]
mod manuals_switch_tests {
    use super::*;

    /// Switching Real manuals ran the pictures' handler: covers and previews thrown away, a run
    /// with requests started. Only the three picture rows change pictures.
    #[test]
    fn real_manuals_alone_changes_no_picture() {
        let on = screenscraper::Show::default();
        let manuals_off = screenscraper::Show { manuals: false, ..on };
        assert!(!pictures_differ(on, manuals_off), "Real manuals: only kept");
        for other in [screenscraper::Show { spines: false, ..on }, screenscraper::Show { labels: false, ..on }, screenscraper::Show { backs: !on.backs, ..on }] {
            assert!(pictures_differ(on, other), "{other:?}: pictures change");
        }
    }
}
