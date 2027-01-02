//! Part of the pocket-ui binary: the App's side of `pocket_ui::achievements` and `pocket_ui::achievements_page`.
//! Settings > RetroAchievements (sign in with the gamepad keyboard, log out), "12 of 40" on the game card and the
//! console page, and the pause menu's Achievements list. The login and the card's lookup run on threads; the UI thread
//! only reads small files and paints.
//!
//! The case line (`achievements::case_line`): "34 of 60 achievements · 56%" on the box's back, the card, beside Continue
//! and on "Where was I?" for a game whose own save says nothing (`app_case_knows` answered and has no line). The tally is
//! the kept file, read once per game and then kept here; a lookup on one worker thread renews it, on Wi-Fi only.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use pocket_ui::achievements::account::Account;
use pocket_ui::cheats::CheatMenu;
use pocket_ui::control;
use pocket_ui::achievements::snapshot::{self, GameSet, Snapshot, Summary, SNAPSHOT_FILE};
use pocket_ui::achievements::lookup::{self, Miss};
use pocket_ui::achievements::{api, case_line, http};
use pocket_ui::achievements_page::{self as page, AchievementsPage, Action, Event, Tone, Typing, View};
use pocket_ui::game_card::{CuratorRow, RowKind};
use pocket_ui::gfx::Canvas;
use pocket_ui::keyboard::Keyboard;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;
use pocket_ui::trophy_browser::{self, BrowserAction, BrowserState, Filter, LowerTrophiesData, PaintLayout, TrophyBrowser};

use super::{App, Item, QuickMenu, SettingsPage, UserEvent, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};
use pocket_ui::achievements::hardcore;
use pocket_ui::achievements::snapshot::State;
use pocket_ui::pause_saves::Saves;

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "RetroAchievements";

/// A game to look up on a worker: the system, the ROM, whether fresh (it just ended), and the account it is asked for:
/// its user name and the generation of the sign-in it was asked under ([`AchievementsUi::switch_account`]).
struct Job {
    system: String,
    rom: PathBuf,
    fresh: bool,
    user: String,
    gen: u64,
}

/// A worker's answers come back one per job in the order the jobs went (one thread each): the App takes them in that
/// order and drops one asked under an earlier sign-in or invalidated when the game ended (`forget`).
type Asked = RefCell<VecDeque<(PathBuf, u64, bool)>>;

/// Where a game's full list stands for the signed-in account. Kept here, so painting only reads it: one fetch at a time,
/// one per game ended, and a failed or offline one is tried again only after `RETRY_AFTER`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetFetch {
    /// Asked; the answer hasn't come.
    Running,
    /// Not asked: no Wi-Fi when it would have been.
    Offline,
    /// The last fetch failed.
    Failed(Setback),
}

/// Why the last question about a game brought nothing, and so how long it rests. The shelf asks for each game it paints
/// and an answer may paint it again: a question that failed without resting would be asked again with every frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Setback {
    /// No answer at this moment: asked again after `RETRY_AFTER`.
    Unanswered(Instant),
    /// The file has no hash to ask with ([`Miss::Unhashable`]): not read again before the game was played
    /// ([`AchievementsUi::forget`]) or someone else signs in, unless an earlier answer names the game (then no hash is needed).
    Unhashable,
}

impl Setback {
    fn of(miss: &Miss) -> Setback {
        match miss {
            Miss::Unhashable => Setback::Unhashable,
            Miss::Unanswered(_) => Setback::Unanswered(Instant::now()),
        }
    }

    /// Whether the game still rests; `named`: a kept hash and id say which game it is ([`lookup::names_game`]).
    fn rests(self, named: bool) -> bool {
        match self {
            Setback::Unanswered(at) => at.elapsed() < RETRY_AFTER,
            Setback::Unhashable => !named,
        }
    }
}

/// How long a game waits after a question that got no answer (its numbers or its list) before it is asked again.
const RETRY_AFTER: Duration = Duration::from_secs(60);

/// What an answer about a game's numbers changed ([`AchievementsUi::take_tally`]).
#[derive(Debug, PartialEq, Eq)]
enum TallyNews {
    /// Nothing that shows: no answer, or one of an earlier sign-in.
    Nothing,
    /// New numbers; `line`: the words on the case differ from before; `other`: the numbers do.
    Kept { summary: Summary, line: bool, other: bool },
}

/// Whether a game's numbers say the same as before, whenever they were asked.
fn same_numbers(before: Option<&Summary>, now: &Summary) -> bool {
    before.is_some_and(|b| (b.game_id, b.unlocked, b.total) == (now.game_id, now.unlocked, now.total))
}

/// How long an answer to "on Wi-Fi?" is kept: the shelf asks for each game it paints.
const WIFI_KEPT: Duration = Duration::from_secs(10);

/// What the App keeps: the open page, the account's name for the Settings list, the lookups under way, the tallies the
/// case lines read, and the per-game trophy browser state + cached sets.
pub(crate) struct AchievementsUi {
    page: Option<AchievementsPage>,
    pub(crate) browser: Option<TrophyBrowser>,
    browser_layout: PaintLayout,
    /// The name shown for the signed-in account.
    signed_in: Option<String>,
    /// The signed-in account's user name: its own tallies, lists and waiting unlocks.
    user: Option<String>,
    /// The sign-in's generation, raised at every sign-in and sign-out; shared with the workers, which drop a job of an
    /// earlier one before asking anything.
    gen: Arc<AtomicU64>,
    /// The jobs sent to the tally worker and to the list worker, in order ([`Asked`]).
    asked_tallies: Asked,
    asked_sets: Asked,
    /// Where each game's full list stands ([`SetFetch`]); none: never asked, or answered.
    set_fetch: RefCell<HashMap<PathBuf, SetFetch>>,
    /// Games asked about whose answer hasn't come back (one question at a time per game).
    looking_up: RefCell<HashSet<PathBuf>>,
    /// Games whose last question about their numbers brought nothing ([`Setback`]); an answer takes them out.
    tally_setbacks: RefCell<HashMap<PathBuf, Setback>>,
    /// Games whose full trophy set is currently being fetched in the background.
    looking_up_sets: RefCell<HashSet<PathBuf>>,
    /// The kept tallies, by game: read at the first look, replaced by each answer (None: no file).
    tallies: RefCell<HashMap<PathBuf, Option<Summary>>>,
    /// Full cached achievement sets, by game (loaded lazily from disk or offline cache, updated on background fetch).
    sets: RefCell<HashMap<PathBuf, Option<GameSet>>>,
    /// Games that ended since their numbers were asked: asked fresh at the next look on Wi-Fi.
    ended: RefCell<HashSet<PathBuf>>,
    /// Games that ended since their full list was fetched: fetched fresh once, then as usual.
    ended_sets: RefCell<HashSet<PathBuf>>,
    worker: OnceCell<mpsc::Sender<Job>>,
    set_worker: OnceCell<mpsc::Sender<Job>>,
    wifi: Cell<Option<(Instant, bool)>>,
    /// `POCKETUI_SNAPSHOT_RA=<unlocked>/<total>`: every game's tally (snapshots only; signed in, nothing asked).
    pub(crate) made_up: Option<Summary>,
    /// Demo trophy set injected for `--snapshot second:trophies:...` (snapshots only).
    pub(crate) made_up_set: Option<GameSet>,
}

impl AchievementsUi {
    /// The on-screen keyboard while the page shows it.
    pub(crate) fn keyboard(&mut self) -> Option<&mut pocket_ui::keyboard::Keyboard> {
        match &mut self.page.as_mut()?.view {
            View::Keyboard(_, kb) => Some(kb),
            _ => None,
        }
    }

    /// Signed in to RetroAchievements (as read at the start and after signing in or out).
    pub(crate) fn signed_in(&self) -> bool {
        self.signed_in.is_some()
    }

    pub fn load(data_dir: &Path) -> AchievementsUi {
        let account = Account::load(data_dir);
        AchievementsUi {
            page: None,
            browser: None,
            browser_layout: PaintLayout::default(),
            signed_in: account.as_ref().map(|a| a.shown_name().to_string()),
            user: account.map(|a| a.username),
            gen: Arc::new(AtomicU64::new(0)),
            asked_tallies: RefCell::default(),
            asked_sets: RefCell::default(),
            set_fetch: RefCell::default(),
            looking_up: RefCell::default(),
            tally_setbacks: RefCell::default(),
            looking_up_sets: RefCell::default(),
            tallies: RefCell::default(),
            sets: RefCell::default(),
            ended: RefCell::default(),
            ended_sets: RefCell::default(),
            worker: OnceCell::new(),
            set_worker: OnceCell::new(),
            wifi: Cell::new(None),
            made_up: None,
            made_up_set: None,
        }
    }

    /// `POCKETUI_SNAPSHOT_RA=34/60`: every game has that tally and the player is signed in (`--snapshot`).
    pub fn make_up(&mut self, spec: &str) {
        let Some((unlocked, total)) = spec.split_once('/').and_then(|(u, t)| Some((u.trim().parse().ok()?, t.trim().parse().ok()?))) else { return };
        self.made_up = Some(Summary { game_id: 1, total, unlocked, updated: u64::MAX, ..Default::default() });
        self.signed_in.get_or_insert_with(|| "RetroFan".into());
        self.user.get_or_insert_with(|| "RetroFan".into());
    }

    /// The game's kept tally for the signed-in account: its file at the first look (offline too), then what the answers
    /// brought. Signed out: none (the numbers are an account's own).
    pub fn tally(&self, data_dir: &Path, system: &str, rom: &Path) -> Option<Summary> {
        let user = self.user.as_deref()?;
        self.tallies.borrow_mut().entry(rom.to_path_buf()).or_insert_with(|| Summary::load_for(data_dir, Some(user), system, rom)).clone()
    }

    /// The badge of a game while browsing (`ra_badge`): signed in, a console RetroAchievements knows, and the kept tally
    /// ([`AchievementsUi::tally`]: memory after the first look). Nothing is asked for here, whatever the tally's age.
    pub fn badge(&self, data_dir: &Path, system: &str, rom: &Path) -> Option<pocket_ui::ra_badge::Badge> {
        self.signed_in.as_ref()?;
        pocket_ui::achievements::consoles::console_id(system)?;
        if let Some(m) = &self.made_up {
            return pocket_ui::ra_badge::Badge::of(m);
        }
        self.tally(data_dir, system, rom).as_ref().and_then(pocket_ui::ra_badge::Badge::of)
    }

    /// The game's cached full trophy list of the signed-in account (its list, else its offline play-session copy, with its
    /// unlocks waiting for the server). Signed out: none.
    pub fn game_set(&self, data_dir: &Path, system: &str, rom: &Path) -> Option<GameSet> {
        if let Some(m) = &self.made_up_set {
            return Some(m.clone());
        }
        let user = self.user.as_deref()?;
        self.sets
            .borrow_mut()
            .entry(rom.to_path_buf())
            .or_insert_with(|| GameSet::load_for_view(data_dir, system, rom, Some(user)))
            .clone()
    }

    /// The account the next jobs are asked for: its user name and the sign-in's generation.
    fn asker(&self) -> Option<(String, u64)> {
        Some((self.user.clone()?, self.gen.load(Ordering::SeqCst)))
    }

    /// Handle the confirmed sign-out here so the page and the shelf follow the file on disk.
    fn settings_press(&mut self, data: &Path, b: Button, retract: impl FnOnce(&Path)) -> Action {
        let Some(page) = self.page.as_mut() else { return Action::Close };
        let action = page.press(b, CONFIRM, CANCEL);
        if action == Action::Logout {
            if remove_account(data, retract) {
                self.switch_account(None);
            } else {
                pocket_ui::ui_sound::refuse();
                if let Some(page) = self.page.as_mut() {
                    page.account = Account::load(data);
                    page.error = Some("Could not save the account change.".into());
                }
            }
        }
        action
    }

    pub(crate) fn web_account(&mut self, account: Option<Account>) {
        self.switch_account(account.as_ref());
        if self.page.is_some() {
            self.page = Some(AchievementsPage::new(account));
        }
    }

    /// A sign-in or sign-out: nothing of the account before stays on screen or counts for the next one. The kept tallies
    /// and lists are read again for the new account, questions under way are forgotten (their answers are dropped when
    /// they come, [`AchievementsUi::answered`]), and the workers drop the jobs still waiting.
    pub fn switch_account(&mut self, account: Option<&Account>) {
        self.signed_in = account.map(|a| a.shown_name().to_string());
        self.user = account.map(|a| a.username.clone());
        self.gen.fetch_add(1, Ordering::SeqCst);
        self.tallies.borrow_mut().clear();
        self.sets.borrow_mut().clear();
        self.looking_up.borrow_mut().clear();
        self.tally_setbacks.borrow_mut().clear();
        self.looking_up_sets.borrow_mut().clear();
        self.set_fetch.borrow_mut().clear();
        self.ended.borrow_mut().clear();
        self.ended_sets.borrow_mut().clear();
        self.browser = None;
    }

    /// Takes the next answer of a worker (`asked`, in the order the jobs went): whether it is still this sign-in's live
    /// answer for `rom`. An answer of an earlier sign-in or from before `forget(rom)` is dropped, never kept or shown.
    fn answered(&self, asked: &Asked, rom: &Path) -> bool {
        let gen = self.gen.load(Ordering::SeqCst);
        // An answer that isn't the oldest outstanding one can't happen with one thread per worker; drop it anyway.
        let mut q = asked.borrow_mut();
        let Some(pos) = q.iter().position(|(r, _, _)| r == rom) else { return false };
        let (_, at, live) = q.remove(pos).expect("position is in the queue");
        live && at == gen
    }

    /// Whether the game's full trophy list should be fetched now (signed in, on Wi-Fi, not already in flight, and
    /// missing/stale/forced, or the game ended since its last fetch). Marks the game in flight. A fetch that failed is
    /// asked again only after its [`Setback`] unless `force` (the player asked); without Wi-Fi the game is marked offline.
    pub fn set_due(
        &self,
        rom: &Path,
        set: Option<&GameSet>,
        summary: Option<&Summary>,
        now: u64,
        force: bool,
        wifi: impl FnOnce() -> bool,
    ) -> Option<bool> {
        if self.made_up.is_some() || self.made_up_set.is_some() || self.user.is_none() || self.looking_up_sets.borrow().contains(rom) {
            return None;
        }
        let named = set.is_some_and(|s| lookup::names_game(&s.hash, s.game_id));
        if !force && matches!(self.set_fetch.borrow().get(rom), Some(SetFetch::Failed(s)) if s.rests(named)) {
            return None;
        }
        let ended = self.ended_sets.borrow().contains(rom);
        let wanted = force || ended || lookup::set_wanted(set, summary, now);
        if !wanted {
            return None;
        }
        let up = match self.wifi.get() {
            Some((at, up)) if at.elapsed() < WIFI_KEPT => up,
            _ => {
                let up = wifi();
                self.wifi.set(Some((Instant::now(), up)));
                up
            }
        };
        if !up {
            self.set_fetch.borrow_mut().insert(rom.to_path_buf(), SetFetch::Offline);
            return None;
        }
        self.looking_up_sets.borrow_mut().insert(rom.to_path_buf());
        self.set_fetch.borrow_mut().insert(rom.to_path_buf(), SetFetch::Running);
        // One fresh fetch per game ended: the next look is an ordinary one.
        self.ended_sets.borrow_mut().remove(rom);
        Some(force || ended)
    }

    /// A fetch couldn't be handed to the worker: the game is free again, and counts as failed for now.
    fn set_not_sent(&self, rom: &Path) {
        self.looking_up_sets.borrow_mut().remove(rom);
        self.set_fetch.borrow_mut().insert(rom.to_path_buf(), SetFetch::Failed(Setback::Unanswered(Instant::now())));
    }

    /// Where the game's list stands ([`SetFetch`]); None: nothing under way or failed.
    pub fn set_fetch(&self, rom: &Path) -> Option<SetFetch> {
        self.set_fetch.borrow().get(rom).copied()
    }

    /// Whether the game is to be looked up now, and then whether fresh (it just ended): signed in, on Wi-Fi, its
    /// numbers old (`lookup::wanted`) or the game ended, and not asked already (`case_line::ask`). `wifi` is asked only
    /// when all else says yes, and kept a moment (the shelf looks at every game it paints). A question that brought nothing
    /// rests first ([`Setback`]). Marks the game asked.
    pub fn due(&self, rom: &Path, known: Option<&Summary>, now: u64, wifi: impl FnOnce() -> bool) -> Option<bool> {
        if self.made_up.is_some() || self.user.is_none() || self.looking_up.borrow().contains(rom) {
            return None;
        }
        let (wanted, ended) = (lookup::wanted(known, now), self.ended.borrow().contains(rom));
        if !(wanted || ended) {
            return None;
        }
        let named = known.is_some_and(|k| lookup::names_game(&k.hash, k.game_id));
        if self.tally_setbacks.borrow().get(rom).is_some_and(|s| s.rests(named)) {
            return None;
        }
        let up = match self.wifi.get() {
            Some((at, up)) if at.elapsed() < WIFI_KEPT => up,
            _ => {
                let up = wifi();
                self.wifi.set(Some((Instant::now(), up)));
                up
            }
        };
        if !case_line::ask(self.user.is_some(), up, wanted, ended) {
            return None;
        }
        self.looking_up.borrow_mut().insert(rom.to_path_buf());
        self.ended.borrow_mut().remove(rom);
        Some(ended)
    }

    /// A question about a game's numbers brought nothing, or couldn't be handed to the worker: the game is free again,
    /// after its rest.
    fn tally_missed(&self, rom: &Path, setback: Setback) {
        self.looking_up.borrow_mut().remove(rom);
        self.tally_setbacks.borrow_mut().insert(rom.to_path_buf(), setback);
    }

    /// The tally worker's answer for `rom`: new numbers are kept, a miss lets the game rest ([`Setback`]).
    fn take_tally(&self, rom: &Path, result: Result<Summary, Miss>) -> TallyNews {
        // An answer asked under an earlier sign-in is another account's: dropped.
        if !self.answered(&self.asked_tallies, rom) {
            return TallyNews::Nothing;
        }
        let summary = match result {
            Ok(s) => s,
            Err(miss) => {
                self.tally_missed(rom, Setback::of(&miss));
                return TallyNews::Nothing;
            }
        };
        self.looking_up.borrow_mut().remove(rom);
        self.tally_setbacks.borrow_mut().remove(rom);
        let before = self.tallies.borrow_mut().insert(rom.to_path_buf(), Some(summary.clone()));
        let before = before.flatten();
        let other = !same_numbers(before.as_ref(), &summary);
        let line = before.and_then(|b| case_line::line(&b)) != case_line::line(&summary);
        TallyNews::Kept { summary, line, other }
    }

    /// Every game's tally read again from its file at its next look: the Mobile view was in front meanwhile and its
    /// player may have kept new ones (`app_android` on resume; the card kept the old count).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn reread(&self) {
        self.tallies.borrow_mut().clear();
        self.sets.borrow_mut().clear();
    }

    /// A game ended: its tally is read again from its file (pocket-core keeps it after playing), any in-flight
    /// pre-play lookup for it is invalidated (preserving FIFO order for the single worker thread), and its numbers and
    /// its list are each asked fresh once.
    pub fn forget(&self, rom: &Path) {
        self.tallies.borrow_mut().remove(rom);
        self.sets.borrow_mut().remove(rom);
        self.looking_up.borrow_mut().remove(rom);
        self.looking_up_sets.borrow_mut().remove(rom);
        self.set_fetch.borrow_mut().remove(rom);
        self.tally_setbacks.borrow_mut().remove(rom);
        for (r, _, live) in self.asked_tallies.borrow_mut().iter_mut() {
            if r == rom {
                *live = false;
            }
        }
        for (r, _, live) in self.asked_sets.borrow_mut().iter_mut() {
            if r == rom {
                *live = false;
            }
        }
        self.ended.borrow_mut().insert(rom.to_path_buf());
        self.ended_sets.borrow_mut().insert(rom.to_path_buf());
    }
}

/// Wi-Fi for the lookups: Android's handheld view asks Android (unmetered Wi-Fi); Linux its status corner (memory).
fn wifi_up() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    return super::app_android::unmetered_wifi();
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    pocket_ui::status_corner::status().wifi
}

/// The one thread that looks games up, one after the other (a shelf of games is one request per console, `lookup`).
fn start_worker(proxy: winit::event_loop::EventLoopProxy<UserEvent>, data: PathBuf, gen: Arc<AtomicU64>) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    let _ = std::thread::Builder::new().name("ra-lookup".into()).spawn(move || {
        let curl = http::system(http::user_agent(None));
        for job in rx {
            // Signed out or in as someone else since it was asked: nothing goes out, nothing is kept.
            let result = job_account(&data, &job, &gen)
                .ok_or_else(other_account)
                .and_then(|account| lookup::lookup(&*curl, &data, &account, &job.system, &job.rom, now_secs(), job.fresh));
            let _ = proxy.send_event(UserEvent::Achievements(Event::Tally { system: job.system, rom: job.rom, result }));
        }
    });
    tx
}

fn other_account() -> Miss {
    Miss::Unanswered("signed in as someone else".into())
}

/// The account a job was asked for, when it is still the one signed in under the same sign-in: else the job is dropped.
fn job_account(data: &Path, job: &Job, gen: &AtomicU64) -> Option<Account> {
    if gen.load(Ordering::SeqCst) != job.gen {
        return None;
    }
    Account::load(data).filter(|a| a.username == job.user)
}

/// Background worker fetching full per-game achievement sets (`lookup::lookup_game_set`) non-blocking off the UI thread.
fn start_set_worker(proxy: winit::event_loop::EventLoopProxy<UserEvent>, data: PathBuf, gen: Arc<AtomicU64>) -> mpsc::Sender<Job> {
    let (tx, rx) = mpsc::channel::<Job>();
    let _ = std::thread::Builder::new().name("ra-game-set".into()).spawn(move || {
        let curl = http::system(http::user_agent(None));
        for job in rx {
            let result = job_account(&data, &job, &gen)
                .ok_or_else(other_account)
                .and_then(|account| lookup::lookup_game_set(&*curl, &data, &account, &job.system, &job.rom, now_secs(), job.fresh));
            let _ = proxy.send_event(UserEvent::Achievements(Event::GameSet { system: job.system, rom: job.rom, result }));
        }
    });
    tx
}

fn view_kind(v: &View) -> u8 {
    match v {
        View::List => 0,
        View::Keyboard(Typing::User, _) => 1,
        View::Keyboard(Typing::Password, _) => 2,
        View::SigningIn => 3,
    }
}

/// What the lower Achievements panel shows of a game: its list, else its progress with the list on its way (`running`) or
/// why not (no Wi-Fi, a failed fetch), never a promise of a list nothing fetches. None: the console desk.
fn lower_data(cached: Option<GameSet>, summary: Option<Summary>, signed_in: bool, running: bool, now: u64) -> Option<LowerTrophiesData> {
    if let Some(set) = cached {
        if !set.has_set() {
            return None;
        }
        let offline_cached = signed_in && !running && lookup::set_wanted(Some(&set), summary.as_ref(), now);
        return Some(LowerTrophiesData::Ready { set, offline_cached });
    }
    let sum = summary.filter(|s| s.game_id != 0 && s.total > 0)?;
    if !signed_in {
        return None;
    }
    Some(if running { LowerTrophiesData::Loading { summary: sum } } else { LowerTrophiesData::Unavailable { summary: sum } })
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl App {
    /// Text for the Settings list: the account's name, or "Off".
    pub(crate) fn achievements_list_value(&self) -> String {
        // Just ">" until the account was read (`startup::Later`).
        let Some(a) = self.achievements.shown() else { return ">".into() };
        format!("{} >", a.signed_in.as_deref().unwrap_or("Off"))
    }

    pub(crate) fn open_achievements(&mut self) -> Option<SettingsPage> {
        self.achievements.get_mut().page = Some(AchievementsPage::new(Account::load(&self.data_dir)));
        Some(SettingsPage::Achievements)
    }

    pub(crate) fn achievements_input(&mut self, b: Button) -> Option<SettingsPage> {
        let back = Some(SettingsPage::List(super::settings_row(SETTINGS_NAME)));
        let generation = self.achievements.get().gen.load(Ordering::SeqCst);
        let Some(page) = self.achievements.get_mut().page.as_mut() else { return back };
        // From memory, never waits (`wifi::ip`).
        page.online = pocket_ui::wifi::ip().is_some();
        if matches!(page.view, View::List) && matches!(b, Button::Up | Button::Down) {
            page.step(if b == Button::Up { -1 } else { 1 });
            return Some(SettingsPage::Achievements);
        }
        match self.achievements.get_mut().settings_press(&self.data_dir, b, retract_external_login) {
            Action::Nothing | Action::Logout => {}
            Action::Close => {
                self.achievements.get_mut().page = None;
                return back;
            }
            Action::Login { username, mut password } => {
                let proxy = self.proxy.clone();
                let spawned = std::thread::Builder::new().name("ra-login".into()).spawn(move || {
                    // One request with the password; the token it brings back is saved, the password forgotten.
                    let curl = http::system(http::user_agent(None));
                    let result = api::login(&*curl, &username, &password);
                    page::wipe(&mut password);
                    let _ = proxy.send_event(UserEvent::AchievementsLogin(generation, result.map_err(|e| e.to_string())));
                });
                if spawned.is_err() {
                    if let Some(page) = self.achievements.get_mut().page.as_mut() {
                        page.event(Event::LoggedIn(Err("Couldn't start the sign-in".into())));
                    }
                }
            }
            // Hardcore for every game from the next start (no game runs while Settings is open).
            Action::Hardcore(on) => {
                let kept = Account::load(&self.data_dir).is_some_and(|mut a| {
                    a.hardcore = on;
                    a.save(&self.data_dir).is_ok()
                });
                if kept {
                    println!("achievements: hardcore {}", if on { "on" } else { "off" });
                } else {
                    pocket_ui::ui_sound::refuse();
                    if let Some(a) = self.achievements.get_mut().page.as_mut().and_then(|p| p.account.as_mut()) {
                        a.hardcore = !on;
                    }
                }
                // The shelf's open cases follow: in Hardcore no game continues from its moment.
                self.frozen_refresh();
            }
        }
        Some(SettingsPage::Achievements)
    }

    pub(crate) fn remove_achievements_account(data: &Path) -> bool {
        remove_account(data, retract_external_login)
    }

    /// A browser may have changed accounts while the password was being checked.
    pub(crate) fn achievements_login(&mut self, generation: u64, result: Result<Account, String>) {
        if self.achievements.get().gen.load(Ordering::SeqCst) != generation {
            return;
        }
        let result = result.and_then(|a| a.save_login(&self.data_dir).map_err(|_| "Could not save the account change.".to_string()));
        self.achievements_event(Event::LoggedIn(result));
    }

    /// News from the achievements' threads. Each arm asks for its own frame, and only for something that shows: the shelf
    /// asks about its games while it is painted, so a frame for an answer that changed nothing would ask again.
    pub(crate) fn achievements_event(&mut self, e: Event) {
        pocket_ui::mark!("ra-answer");
        match e {
            Event::LoggedIn(result) => {
                if let Ok(a) = &result {
                    self.achievements.get_mut().switch_account(Some(a));
                    self.request_redraw();
                    self.second_redraw();
                }
                // The open page says who is signed in now, or why it didn't work.
                if let Some(p) = self.achievements.get_mut().page.as_mut() {
                    p.event(Event::LoggedIn(result));
                    self.request_redraw();
                }
            }
            Event::Tally { system, rom, result } => {
                let TallyNews::Kept { summary, line, other } = self.achievements.get_mut().take_tally(&rom, result) else { return };
                if let Some(open) = self.card.as_mut().filter(|o| o.path == rom && o.system == system) {
                    open.card.data.achievements = summary.text();
                    self.card_rows_again();
                    self.request_redraw();
                }
                // The box's back says it too. Only when it says something else: the box asks as it is made.
                if other {
                    self.box_facts_came(Some(&rom));
                }
                if line {
                    self.request_redraw();
                    self.second_redraw();
                }
            }
            Event::GameSet { system, rom, result } => {
                if !self.achievements.get().answered(&self.achievements.get().asked_sets, &rom) {
                    return;
                }
                self.achievements.get().looking_up_sets.borrow_mut().remove(&rom);
                match &result {
                    Ok(_) => self.achievements.get().set_fetch.borrow_mut().remove(&rom),
                    Err(miss) => self.achievements.get().set_fetch.borrow_mut().insert(rom.clone(), SetFetch::Failed(Setback::of(miss))),
                };
                match result {
                    Ok(set) => {
                        let summary = set.summary();
                        let before = self.achievements.get().sets.borrow().get(&rom).cloned().flatten().map(|s| s.summary());
                        let other = !same_numbers(before.as_ref(), &summary);
                        self.achievements.get().sets.borrow_mut().insert(rom.clone(), Some(set.clone()));
                        self.achievements.get().tallies.borrow_mut().insert(rom.clone(), Some(summary.clone()));
                        if let Some(open) = self.card.as_mut().filter(|o| o.path == rom && o.system == system) {
                            open.card.data.achievements = summary.text();
                            self.card_rows_again();
                        }
                        if other {
                            self.box_facts_came(Some(&rom));
                        }
                        if let Some(browser) = self.achievements.get_mut().browser.as_mut().filter(|b| b.rom == rom && b.system == system) {
                            browser.apply_fetched(set);
                        }
                        self.request_redraw();
                        self.second_redraw();
                    }
                    Err(_) => {
                        if let Some(browser) = self.achievements.get_mut().browser.as_mut().filter(|b| b.rom == rom && b.system == system) {
                            browser.apply_offline();
                            self.request_redraw();
                        }
                        // The lower panel stops promising a list (`SetFetch::Failed`).
                        self.second_redraw();
                    }
                }
            }
        }
    }

    /// Where the page stands: a change is what the menu sounds and haptics answer.
    pub(crate) fn achievements_row(&self) -> Option<(u8, bool, bool, usize, bool)> {
        self.achievements.loaded()?.page.as_ref().map(|p| (view_kind(&p.view), p.signed_in(), p.confirm_logout, p.sel, p.hardcore()))
    }

    /// "12 of 40 achievements" for a game's card: what is known now, and a lookup when that is old or missing
    /// (signed in, on Wi-Fi; `lookup::wanted` keeps it to once an hour per game). Also warms the full per-game
    /// trophy list in the background when the game has a known set so opening the browser is instant. Nothing, and
    /// nothing asked, before the account was read: `card_facts_came` brings it then.
    pub(crate) fn card_achievements(&mut self, system: &str, path: &Path) -> Option<String> {
        pocket_ui::achievements::consoles::console_id(system)?;
        let a = self.achievements.shown()?;
        let known = match &a.made_up {
            Some(m) => Some(m.clone()),
            None => {
                // Read again from its file (the card opens rarely; pocket-core may have kept new numbers).
                a.tallies.borrow_mut().remove(path);
                a.tally(&self.data_dir, system, path)
            }
        };
        self.achievements_refresh(system, path, known.as_ref());
        if known.as_ref().is_some_and(|s| s.game_id != 0 && s.total > 0) {
            let cached_set = self.achievements.get().game_set(&self.data_dir, system, path);
            let _ = self.achievements_set_refresh(system, path, cached_set.as_ref(), known.as_ref(), false);
        }
        known.and_then(|s| s.text())
    }

    /// No background question now: a snapshot, or a handheld that sleeps (nobody sees the answer; the frame after waking
    /// asks).
    fn achievements_quiet(&self) -> bool {
        super::snapshot_run() || self.sleep.state() != pocket_ui::sleep::State::Awake
    }

    /// Asks the worker about the game when `AchievementsUi::due` says so. Never in a snapshot or asleep.
    fn achievements_refresh(&self, system: &str, path: &Path, known: Option<&Summary>) {
        if self.achievements_quiet() {
            return;
        }
        let Some((user, gen)) = self.achievements.get().asker() else { return };
        let Some(fresh) = self.achievements.get().due(path, known, now_secs(), wifi_up) else { return };
        let tx = self.achievements.get().worker.get_or_init(|| start_worker(self.proxy.clone(), self.data_dir.clone(), self.achievements.get().gen.clone()));
        let job = Job { system: system.to_string(), rom: path.to_path_buf(), fresh, user, gen };
        if tx.send(job).is_ok() {
            pocket_ui::mark!("ra-ask", "{system}");
            self.achievements.get().asked_tallies.borrow_mut().push_back((path.to_path_buf(), gen, true));
        } else {
            // The worker is gone: the game is free to be asked again, after a while.
            self.achievements.get().tally_missed(path, Setback::Unanswered(Instant::now()));
        }
    }

    /// Enqueues a non-blocking background fetch for a game's full trophy list when due. Returns true if a fetch is in flight.
    pub(crate) fn achievements_set_refresh(
        &self,
        system: &str,
        path: &Path,
        set: Option<&GameSet>,
        summary: Option<&Summary>,
        force: bool,
    ) -> bool {
        if self.achievements.get().looking_up_sets.borrow().contains(path) {
            return true;
        }
        if self.achievements_quiet() {
            return false;
        }
        let Some((user, gen)) = self.achievements.get().asker() else { return false };
        let Some(fresh) = self.achievements.get().set_due(path, set, summary, now_secs(), force, wifi_up) else {
            return false;
        };
        let tx = self.achievements.get().set_worker.get_or_init(|| start_set_worker(self.proxy.clone(), self.data_dir.clone(), self.achievements.get().gen.clone()));
        let job = Job { system: system.to_string(), rom: path.to_path_buf(), fresh, user, gen };
        if tx.send(job).is_ok() {
            self.achievements.get().asked_sets.borrow_mut().push_back((path.to_path_buf(), gen, true));
            true
        } else {
            self.achievements.get().set_not_sent(path);
            false
        }
    }

    /// Game card action row (`RowKind::Achievements`): shown on RetroAchievements-capable
    /// systems outside Kids mode whenever the player is signed in or a cached achievement set/tally exists for the game.
    pub(crate) fn card_achievements_row(&self, system: &str, path: &Path) -> Option<CuratorRow> {
        if self.kids_live() {
            return None;
        }
        pocket_ui::achievements::consoles::console_id(system)?;
        let a = self.achievements.shown()?;
        let summary = a.made_up.clone().or_else(|| a.tally(&self.data_dir, system, path));
        let set = a.game_set(&self.data_dir, system, path);
        let has_known_set = set.as_ref().is_some_and(GameSet::has_set)
            || summary.as_ref().is_some_and(|s| s.game_id != 0 && s.total > 0);
        let known_no_set = !has_known_set
            && (set.as_ref().is_some_and(|s| s.game_id == 0 || s.achievements.is_empty())
                || summary.as_ref().is_some_and(|s| s.game_id == 0));
        if known_no_set {
            return None;
        }
        if !a.signed_in() && !has_known_set {
            return None;
        }
        let line = trophy_browser::card_row_line(summary.as_ref(), set.as_ref(), a.signed_in());
        Some(CuratorRow {
            kind: RowKind::Achievements,
            title: "Achievements".into(),
            line,
        })
    }

    /// True while the per-game RetroAchievements browser is open over a game card.
    pub(crate) fn trophies_over_card(&self) -> bool {
        self.running.is_none() && self.settings_page.is_none() && self.achievements.loaded().is_some_and(|a| a.browser.is_some())
    }

    /// Compact mark for `app_where` sound/haptic feedback.
    pub(crate) fn trophies_mark(&self) -> Option<(u8, u8, usize, usize, usize)> {
        self.achievements.loaded()?.browser.as_ref().map(TrophyBrowser::mark)
    }

    /// Opens the browsable per-game RetroAchievements view from the currently open game card.
    pub(crate) fn open_trophies_for_card(&mut self) {
        let Some((system, name, path)) = self.card.as_ref().map(|o| (o.system.clone(), o.name.clone(), o.path.clone())) else {
            return;
        };
        let sys_label = super::system_label(&self.systems, &system);
        let stripe = super::stripe(&system);
        let signed_in = self.achievements.get().signed_in();
        let cached = self.achievements.get().game_set(&self.data_dir, &system, &path);
        let summary = self.achievements.get().made_up.clone().or_else(|| self.achievements.get().tally(&self.data_dir, &system, &path));
        let will_refresh = signed_in && self.achievements_set_refresh(&system, &path, cached.as_ref(), summary.as_ref(), false);
        self.achievements.get_mut().browser = Some(TrophyBrowser::open(
            system,
            sys_label,
            name,
            path,
            stripe,
            signed_in,
            cached,
            summary,
            will_refresh,
        ));
        self.request_redraw();
    }

    /// Gamepad input for the open per-game trophy browser.
    pub(crate) fn trophies_input(&mut self, b: Button) {
        let Some(browser) = self.achievements.get_mut().browser.as_mut() else { return };
        match browser.press(b, CONFIRM, CANCEL) {
            BrowserAction::Nothing => {}
            BrowserAction::Close => {
                self.achievements.get_mut().browser = None;
            }
            BrowserAction::Refresh => {
                let (system, rom) = (browser.system.clone(), browser.rom.clone());
                let cached = browser.set().cloned();
                let summary = self.achievements.get().tally(&self.data_dir, &system, &rom);
                if self.achievements_set_refresh(&system, &rom, cached.as_ref(), summary.as_ref(), true) {
                    if let Some(browser) = self.achievements.get_mut().browser.as_mut() {
                        browser.start_refresh();
                    }
                } else if let Some(browser) = self.achievements.get_mut().browser.as_mut() {
                    browser.apply_offline();
                }
            }
        }
    }

    /// Touch tap inside the per-game trophy browser: switches filter pills or selects a card row.
    #[allow(dead_code)]
    pub(crate) fn trophies_touch_tap(&mut self, x: f32, y: f32) -> bool {
        let (ix, iy) = (x as i32, y as i32);
        let filter_hit = self
            .achievements
            .get()
            .browser_layout
            .filter_areas
            .into_iter()
            .find_map(|(filter, area)| {
                (area.w > 0 && area.h > 0 && ix >= area.x && ix < area.x + area.w && iy >= area.y && iy < area.y + area.h).then_some(filter)
            });
        if let Some(filter) = filter_hit {
            if let Some(browser) = self.achievements.get_mut().browser.as_mut() {
                browser.set_filter(filter);
                return true;
            }
        }
        let card_hit = self
            .achievements
            .get()
            .browser_layout
            .visible_cards
            .iter()
            .find_map(|&(vis_idx, area)| {
                (ix >= area.x && ix < area.x + area.w && iy >= area.y && iy < area.y + area.h).then_some(vis_idx)
            });
        if let Some(vis_idx) = card_hit {
            if let Some(browser) = self.achievements.get_mut().browser.as_mut() {
                browser.sel = vis_idx;
                return true;
            }
        }
        false
    }

    /// Paints the full-screen per-game RetroAchievements browser.
    pub(crate) fn paint_trophies(&mut self, c: &mut Canvas) {
        let Some(mut browser) = self.achievements.get_mut().browser.take() else { return };
        self.status_pill(c);
        let data_dir = self.data_dir.clone();
        let layout = trophy_browser::paint_trophy_browser(c, &mut self.text, &mut self.hits, &mut browser, Some(&data_dir));
        self.achievements.get_mut().browser_layout = layout;
        self.achievements.get_mut().browser = Some(browser);
    }

    /// `--snapshot trophies[:ready|:locked|:unlocked|:mastered|:offline|:loading|:empty|:signed-out]`
    pub(crate) fn trophies_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("trophies").filter(|r| r.is_empty() || r.starts_with(':')) else {
            return false;
        };
        let mode = rest.trim_start_matches(':');
        let mastered = mode == "mastered";
        let set = trophy_browser::demo_game_set(mastered);
        let mut browser = TrophyBrowser {
            system: "gba".into(),
            system_label: "Game Boy Advance".into(),
            game_title: set.title.clone(),
            rom: PathBuf::from("/roms/gba/Chrono Lantern.gba"),
            stripe: super::stripe("gba"),
            state: match mode {
                "signed-out" => BrowserState::NotSignedIn,
                "loading" => BrowserState::Loading { summary: Some(set.summary()) },
                "empty" => BrowserState::NoSet,
                "offline" => BrowserState::Ready { set, offline_cached: true, refreshing: false },
                _ => BrowserState::Ready { set, offline_cached: false, refreshing: false },
            },
            filter: match mode {
                "locked" => Filter::Locked,
                "unlocked" => Filter::Unlocked,
                _ => Filter::All,
            },
            sel: 0,
            top: 0,
        };
        if mode.is_empty() || mode == "ready" {
            browser.sel = 0;
        }
        self.achievements.get_mut().browser = Some(browser);
        true
    }

    /// Data for the optional dual-screen lower achievements panel (`LowerMode::Achievements`).
    /// Returns `None` when the selected game has no achievements or the player is signed out with no cached list,
    /// allowing the lower screen to fall back cleanly to the 3D console desk. Only reads: whether a list is being fetched
    /// is the game's [`SetFetch`], decided when the panel's game changed ([`App::achievements_lower_follow`]).
    pub(crate) fn lower_deck_achievements(&self, system: &str, path: &Path) -> Option<LowerTrophiesData> {
        pocket_ui::achievements::consoles::console_id(system)?;
        let a = self.achievements.shown()?;
        let cached = a.game_set(&self.data_dir, system, path);
        let summary = a.made_up.clone().or_else(|| a.tally(&self.data_dir, system, path));
        let running = a.set_fetch(path) == Some(SetFetch::Running);
        lower_data(cached, summary, a.signed_in(), running, now_secs())
    }

    /// The lower panel's game changed (`make_deck`), or the account was read (`later_ready`): its full list is asked for
    /// when due. Never while painting; a repaint reads where the fetch stands ([`App::lower_deck_achievements`]).
    pub(crate) fn achievements_lower_follow(&self, system: &str, path: &Path) {
        if self.second_screen_mode() != pocket_ui::second_screen::LowerMode::Achievements {
            return;
        }
        let Some(a) = self.achievements.shown().filter(|a| a.signed_in()) else { return };
        if pocket_ui::achievements::consoles::console_id(system).is_none() {
            return;
        }
        let cached = a.game_set(&self.data_dir, system, path);
        let summary = a.made_up.clone().or_else(|| a.tally(&self.data_dir, system, path));
        match cached {
            Some(set) if set.has_set() => {
                let _ = self.achievements_set_refresh(system, path, Some(&set), summary.as_ref(), false);
            }
            // RetroAchievements has no list for it.
            Some(_) => {}
            // Known to have achievements, or not looked up yet: warmed in the background.
            None if summary.as_ref().is_none_or(|s| s.game_id != 0 && s.total > 0) => {
                let _ = self.achievements_set_refresh(system, path, None, summary.as_ref(), false);
            }
            None => {}
        }
    }

    /// "34 of 60 achievements · 56%" for a game with a set and at least one unlock, when signed in (`case_line`). Its kept
    /// tally, read once; renewed in the background (`achievements_refresh`). Progress from saves off (Cozy extras):
    /// nothing, as for the line from the save.
    pub(crate) fn achievements_line(&self, system: &str, path: &Path) -> Option<String> {
        if !pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::ProgressFromSaves) {
            return None;
        }
        let a = self.achievements.shown()?;
        a.signed_in.as_ref()?;
        pocket_ui::achievements::consoles::console_id(system)?;
        if let Some(m) = &a.made_up {
            return case_line::line(m);
        }
        let known = a.tally(&self.data_dir, system, path);
        self.achievements_refresh(system, path, known.as_ref());
        known.as_ref().and_then(case_line::line)
    }

    /// The badge on the selected case while browsing ("12/40", gold once mastered; `ra_badge`): signed in, a console
    /// RetroAchievements knows, and the game's kept tally with a set and an unlock. Only reads the tally kept in memory
    /// (its file once, at the first look, as the case line does); never asks RetroAchievements, so scrolling stays
    /// offline and smooth.
    pub(crate) fn achievements_badge(&self, item: Item) -> Option<pocket_ui::ra_badge::Badge> {
        let a = self.achievements.shown()?;
        a.signed_in.as_ref()?;
        let (system, path) = self.item_rom(item)?;
        a.badge(&self.data_dir, &system, &path)
    }

    /// Paints the selected case's badge on its front `(x, y, w, h)` ([`App::achievements_badge`]), when it has one.
    pub(crate) fn paint_achievements_badge(&mut self, c: &mut Canvas, item: Item, front: (i32, i32, i32, i32)) {
        if let Some(badge) = self.achievements_badge(item) {
            pocket_ui::ra_badge::paint_on_front(c, &mut self.text, badge, front);
        }
    }

    /// A game ended: its tally is read again and asked fresh (`AchievementsUi::forget`).
    pub(crate) fn achievements_forget(&self, rom: &Path) {
        self.achievements.get().forget(rom);
    }

    /// "35 of 120 achievements in 3 games" for a console page, from the games' tallies.
    pub(crate) fn console_achievements(&self, s: usize) -> Option<String> {
        let sys = self.systems.get(s)?;
        pocket_ui::achievements::consoles::console_id(&sys.name)?;
        snapshot::console_tally(&self.data_dir, &sys.name, sys.games.iter().map(|g| g.path.as_path())).map(snapshot::console_text)
    }

    /// The running game's achievements for the pause menu, when pocket-core has written them for this very game.
    pub(crate) fn menu_achievements(rom: &Path) -> Option<Snapshot> {
        Snapshot::read(Path::new(SNAPSHOT_FILE), rom)
    }

    /// `--snapshot achievements[:in|:user|:password|:signing|:error|:confirm]`: the page with made-up data.
    pub(crate) fn achievements_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("achievements").filter(|r| r.is_empty() || r.starts_with(':')) else {
            return false;
        };
        let mode = rest.trim_start_matches(':');
        let account = Account {
            username: "RetroFan".into(),
            token: "x".into(),
            display_name: String::new(),
            hardcore: false,
        };
        // "hardcore" / "hardcore-on": signed in, the Hardcore row selected, off or on.
        let signed_in = matches!(mode, "in" | "confirm" | "hardcore" | "hardcore-on");
        let account = Account { hardcore: mode == "hardcore-on", ..account };
        let mut p = AchievementsPage::new(signed_in.then_some(account));
        // The row shows here even while pocket-ui doesn't offer Hardcore (`hardcore::OFFERED`): its words are checked.
        if mode.starts_with("hardcore") {
            p.hardcore_offered = true;
            p.sel = 1;
        }
        match mode {
            "user" => {
                p.press(CONFIRM, CONFIRM, CANCEL);
                if let View::Keyboard(_, kb) = &mut p.view {
                    kb.text = "RetroFan".into();
                }
            }
            "password" | "signing" => {
                p.press(CONFIRM, CONFIRM, CANCEL);
                if let View::Keyboard(_, kb) = &mut p.view {
                    kb.text = "RetroFan".into();
                }
                p.press(Button::Start, CONFIRM, CANCEL);
                if let View::Keyboard(_, kb) = &mut p.view {
                    kb.text = "hunter2".into();
                }
                if mode == "signing" {
                    p.press(Button::Start, CONFIRM, CANCEL);
                }
            }
            "offline" => {
                p.online = false;
                p.press(CONFIRM, CONFIRM, CANCEL);
            }
            "error" => p.event(Event::LoggedIn(Err("Invalid user/password combination. Please try again.".into()))),
            "confirm" => {
                p.press(CONFIRM, CONFIRM, CANCEL);
            }
            _ => {}
        }
        self.achievements.get_mut().signed_in = p.account.as_ref().map(|a| a.shown_name().to_string());
        self.achievements.get_mut().page = Some(p);
        self.settings_page = Some(SettingsPage::Achievements);
        true
    }

    pub(crate) fn paint_achievements(&mut self, c: &mut Canvas) {
        let Some(page) = self.achievements.get_mut().page.take() else { return };
        c.clear(pal().void);
        match &page.view {
            View::Keyboard(typing, kb) => self.paint_achievements_keyboard(c, *typing, kb, &page.username),
            _ => self.paint_achievements_page(c, &page),
        }
        self.achievements.get_mut().page = Some(page);
    }

    fn paint_achievements_keyboard(&mut self, c: &mut Canvas, typing: Typing, kb: &Keyboard, username: &str) {
        let heading = match typing {
            Typing::User => "User name".to_string(),
            Typing::Password => format!("Password for {username}"),
        };
        let heading = self.text.fit(Face::Title, 50, &heading, c.w - 2 * MARGIN);
        self.text.draw(c, Face::Title, 50, MARGIN, 110, pal().chalk, &heading);
        // The password shows as dots, the character just typed stays readable.
        let shown = Keyboard {
            text: if typing == Typing::Password {
                page::masked(&kb.text)
            } else {
                kb.text.clone()
            },
            row: kb.row,
            col: kb.col,
            shift: kb.shift,
            symbols: kb.symbols,
            search: kb.search,
        };
        let done = if typing == Typing::User { "Next" } else { "Sign in" };
        let note = match typing {
            Typing::User => "Your user name on retroachievements.org.",
            Typing::Password => page::password_note_in(pocket_ui::device::android_profile()),
        };
        pocket_ui::setup::paint_keyboard_noted(c, &mut self.text, &shown, done, note);
        pocket_ui::keyboard::register_touch(&mut self.hits, &shown, (c.w, c.h), true);
        self.keyboard_hints(c, &[("A", "Type"), ("B", "Delete"), ("X", "Shift"), ("Y", "Symbols"), ("START", done)]);
    }

    fn paint_achievements_page(&mut self, c: &mut Canvas, page: &AchievementsPage) {
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        // Sign in, or Log out with the account at the right and Hardcore under it (`achievements::hardcore`).
        let rows: Vec<(&str, String)> = std::iter::once((page.label(), page.value()))
            .chain((page.rows() > 1).then(|| ("Hardcore", page.hardcore_value().to_string())))
            .collect();
        for (i, (name, value)) in rows.iter().enumerate() {
            let y = top + i as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let selected = i == page.sel;
            let ink = if selected { pal().ink } else { pal().text };
            let w = self.text.width(Face::Body, font, name) + 2 * NU_BTN_PAD;
            if selected {
                pocket_ui::kit::selection(c, pad, y, right - pad, row);
            }
            self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, ink, name);
            let value = self.text.fit(Face::Body, font, value, right - pad - 2 * NU_BTN_PAD - w - 40);
            self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, ink, &value);
        }
        self.hits.list(page.sel, rows.len(), 0.0, row as f32);

        // The status, then what RetroAchievements is and how it works here.
        let (left, width) = (pad + NU_BTN_PAD, c.w - 2 * (pad + NU_BTN_PAD));
        let mut y = top + rows.len() as i32 * row + 44;
        let (status, tone) = page.status();
        let (status, color) = match tone {
            Tone::Good => (status, pal().chalk),
            Tone::Quiet => (status, pal().dust),
            Tone::Busy => (format!("{status}…"), pal().dust),
            Tone::Alert => (status, pal().alert),
        };
        // The state in a panel, as Performance & fan's readout (`kit::panel`).
        let lines = self.text.wrap(Face::Title, 44, &status, width);
        let shown = lines.len().clamp(1, 2) as i32;
        let panel_top = y - 30;
        // Hangul, hanzi and Vietnamese stacked marks stand taller than capitals, and what the label reaches below its
        // line grows with the type: the state goes down by what it needs to stay clear of the label (`Text::step_under`;
        // 48 for Latin text).
        let first_line = lines.first().cloned().unwrap_or_default();
        let label = self.text.translated("Status").to_string();
        let step = self.text.step_under((Face::Body, 24, &label), (Face::Title, 44, &first_line), 48, 6);
        let under = 24 + pocket_ui::type_scale::grow(44);
        let shift = pocket_ui::kit::state_panel_shift(&mut self.text, &label, under);
        let panel_h = 30 + step + (shown - 1) * pocket_ui::type_scale::line(44, 8) + under;
        pocket_ui::kit::panel(c, pad, panel_top, c.w - 2 * pad, panel_h);
        self.text.draw(c, Face::Body, 24, left, y + shift, pal().dust, "Status");
        y += step;
        for line in lines.iter().take(2) {
            self.text.draw(c, Face::Title, 44, left, y + shift, color, line);
            y += pocket_ui::type_scale::line(44, 8);
        }
        y = y.max(panel_top + panel_h + 40);
        let hints = page.hints();
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, &hints, page.describe(), 2, pal().text);
        let foot_top = pocket_ui::kit::footer_reserved_top(c.h, 2);
        // A short screen (768 lines) sets the three paragraphs smaller so that they end above the footer; where they
        // still don't fit (a wide face, a small screen) one size smaller, and what is left over is not painted.
        let first = if pocket_ui::kit::short_screen(c.h) { 24 } else { 28 };
        let room = foot_top - 12 - y;
        let height = |text: &mut pocket_ui::text::Text, px: u32| -> i32 {
            page::about_in(pocket_ui::device::android_profile()).iter().map(|p| text.wrap_prose(Face::Body, px, p, width).len() as i32 * pocket_ui::type_scale::line(px, 10) + 14).sum()
        };
        let about = if height(&mut self.text, first) <= room { first } else { first - 4 };
        'paragraphs: for p in page::about_in(pocket_ui::device::android_profile()) {
            for line in self.text.wrap_prose(Face::Body, about, p, width) {
                if y + pocket_ui::type_scale::px(about) as i32 / 4 > foot_top - 12 {
                    break 'paragraphs;
                }
                self.text.draw(c, Face::Body, about, left, y, pal().dust, &line);
                y += pocket_ui::type_scale::line(about, 10);
            }
            y += 14;
        }
    }
}

/// Hardcore (`achievements::hardcore`): pocket-core's slots aren't in the menu then, one line says why.
pub(crate) fn hardcore_saves(saves: Saves, hardcore: bool) -> Saves {
    if hardcore && saves == Saves::Slots {
        Saves::InGame(hardcore::MENU_LINE)
    } else {
        saves
    }
}

/// The pause menu's Achievements page's first row, while the game's achievements load or run: Hardcore, On or Off,
/// with what A does. None for a game they don't run in (nothing for Hardcore to keep).
pub(crate) fn hardcore_row(menu: &QuickMenu) -> Option<(String, String, String)> {
    if !hardcore::OFFERED {
        return None;
    }
    let snap = menu.achievements.as_ref().filter(|s| menu.hosted && matches!(s.state, State::Loading | State::Ready))?;
    let (value, desc) = match (snap.hardcore, menu.hardcore_ask) {
        (true, _) => ("On", "No save states, rewind or cheats; unlocks count as hardcore.\nA turns it off for every game: states and rewind come back."),
        (false, true) => ("Start again?", "Press A again: the game starts again in Hardcore, from its power-on.\nWhat you did since your last in-game save is lost. B keeps Hardcore off."),
        (false, false) => ("Off", "Hardcore: unlocks count as hardcore on the site, without states, rewind or cheats.\nA turns it on for every game; this game starts again."),
    };
    Some(("Hardcore".into(), value.into(), desc.into()))
}

/// The pause menu's Achievements page: the Hardcore row first (when there is one), then the game's list.
pub(crate) fn menu_page_rows(menu: &QuickMenu) -> Vec<(String, String, String)> {
    let snap = menu.achievements.clone().unwrap_or_default();
    hardcore_row(menu).into_iter().chain(page::menu_rows(&snap)).collect()
}

impl App {
    /// A on the pause menu's Hardcore row. Off → asks once, then keeps Hardcore for every game, tells pocket-core (which
    /// starts the game again, as RetroAchievements asks) and goes back to the game. On → off at once: Save, Load,
    /// Earlier and Cheats are back in the menu.
    pub(crate) fn hardcore_pressed(&mut self) {
        let Some(menu) = self.menu.as_mut() else { return };
        let on = menu.achievements.as_ref().is_some_and(|a| a.hardcore);
        if !on && !menu.hardcore_ask {
            menu.hardcore_ask = true;
            return;
        }
        menu.hardcore_ask = false;
        let kept = Account::load(&self.data_dir).is_some_and(|mut a| {
            a.hardcore = !on;
            a.save(&self.data_dir).is_ok()
        });
        if !kept || !control::pocket_core(&format!("{} {}", hardcore::COMMAND, if on { "off" } else { "on" })) {
            pocket_ui::ui_sound::refuse();
            return;
        }
        println!("achievements: hardcore {} in the game", if on { "off" } else { "on" });
        if !on {
            // pocket-core starts the game over for Hardcore, which has no moment to start again on.
            self.back_to_game(None);
            return;
        }
        if let Some(a) = menu.achievements.as_mut() {
            a.hardcore = false;
        }
        menu.saves = Saves::Slots;
        if let Some(s) = menu.settings.as_mut() {
            s.hardcore = false;
        }
        menu.without_saving = !self.remember_quit;
        if let Some(run) = self.running.as_ref() {
            menu.cheats = CheatMenu::load(&self.data_dir, &run.system, &run.path);
            menu.earlier = super::app_earlier::row_at_open(run, menu.saves, menu.settings.as_ref(), &self.data_dir);
        }
    }
}

fn remove_account(data: &Path, retract: impl FnOnce(&Path)) -> bool {
    retract(data);
    Account::remove(data)
}

fn retract_external_login(_data: &Path) {
    // ROCKNIX's emulators sign out too: what pocket-ui handed over is taken back, on a thread (it may wait for
    // ROCKNIX's lock); what fails there is taken back at the next game start.
    #[cfg(not(target_os = "android"))]
    if let Some(paths) = pocket_ui::achievements::rocknix::Paths::device(_data) {
        let _ = retract_copies(paths);
    }
}

#[cfg(not(target_os = "android"))]
fn retract_copies(paths: pocket_ui::achievements::rocknix::Paths) -> std::io::Result<std::thread::JoinHandle<bool>> {
    std::thread::Builder::new().name("ra-rocknix".into()).spawn(move || pocket_ui::achievements::rocknix::forget(&paths))
}

/// A made-up game's list for `--snapshot achievements-menu` and `achievements-list:<row>`.
pub(crate) fn demo_snapshot() -> Snapshot {
    use pocket_ui::achievements::snapshot::{Entry, State};
    let e = |id: u32, title: &str, description: &str, points: u32, unlocked: bool, progress: &str| Entry {
        id,
        title: title.into(),
        description: description.into(),
        points,
        unlocked,
        progress: progress.into(),
        percent: 0.0,
        unsupported: false,
    };
    let achievements = vec![
        e(4, "Town planner", "Build a town of 1,000 people.", 10, false, "612/1000"),
        e(5, "Power for all", "Connect every building to a power plant.", 5, false, ""),
        e(6, "Clean air", "Reach a year without pollution warnings.", 25, false, ""),
        e(7, "Metropolis", "Grow the city to 10,000 people.", 50, false, "612/10000"),
        e(1, "First street", "Build your first road.", 1, true, ""),
        e(2, "Open for business", "Zone a commercial area.", 2, true, ""),
        e(3, "Ribbon cutting", "Open a school.", 5, true, ""),
    ];
    let points = achievements.iter().map(|a| a.points).sum();
    let points_unlocked = achievements.iter().filter(|a| a.unlocked).map(|a| a.points).sum();
    Snapshot {
        rom: String::new(),
        state: State::Ready,
        message: String::new(),
        user: "RetroFan".into(),
        game: "uCity".into(),
        game_id: 1,
        unlocked: 3,
        total: achievements.len() as u32,
        points,
        points_unlocked,
        waiting: 0,
        hardcore: false,
        achievements,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn signed_in(dir: &Path) -> AchievementsUi {
        AchievementsUi { signed_in: Some("RetroFan".into()), user: Some("RetroFan".into()), ..AchievementsUi::load(dir) }
    }

    fn account(name: &str, shown: &str) -> Account {
        Account { username: name.into(), token: "Tk".into(), display_name: shown.into(), hardcore: false }
    }

    #[test]
    fn confirmed_settings_logout_retracts_the_external_login_and_removes_the_account() {
        use pocket_ui::achievements::rocknix::{self, Paths};
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let paths = Paths {
            system_cfg: data.join("system.cfg"),
            retroarch_cfg: data.join("retroarch.cfg"),
            copies: vec![],
            mark: data.join(rocknix::MARK),
        };
        let a = account("RetroFan", "Fan");
        a.save(data).unwrap();
        std::fs::write(&paths.system_cfg, "").unwrap();
        rocknix::before_start(&paths, Some(&a), "dolphin");
        let mut ui = AchievementsUi::load(data);
        ui.page = Some(AchievementsPage::new(Some(a)));
        for confirmed in [false, true] {
            ui.settings_press(data, CONFIRM, |data| {
                assert!(Account::path(data).exists());
                assert!(retract_copies(paths.clone()).unwrap().join().unwrap());
            });
            assert_eq!(ui.signed_in(), !confirmed);
            assert_eq!(Account::path(data).exists(), !confirmed);
            assert_eq!(paths.mark.exists(), !confirmed);
            assert_eq!(std::fs::read_to_string(&paths.system_cfg).unwrap().contains("=Tk"), !confirmed);
        }
    }

    /// A sign-in of another account: an answer asked for the one before is dropped (never kept as the new one's), the
    /// workers drop the jobs still waiting, and the new account reads its own tallies and its own waiting unlocks, by its
    /// user name, not the name shown. Before, the card and the lower panel went on showing the account before's numbers,
    /// and a name shown that differs from the user name hid the account's own waiting unlocks.
    #[test]
    fn a_new_sign_in_never_shows_the_account_before() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let mut ui = signed_in(data);
        tally(34, 1).save_for(data, Some("RetroFan"), "gba", rom);
        tally(2, 1).save_for(data, Some("Other"), "gba", rom);
        assert_eq!(ui.tally(data, "gba", rom).map(|t| t.unlocked), Some(34));
        // A question goes out for RetroFan (as `achievements_refresh` sends it).
        let (user, gen) = ui.asker().unwrap();
        assert_eq!(ui.due(rom, None, 1000, || true), Some(false));
        ui.asked_tallies.borrow_mut().push_back((rom.to_path_buf(), gen, true));
        let job = Job { system: "gba".into(), rom: rom.to_path_buf(), fresh: false, user, gen };

        let other = account("Other", "Captain Other");
        other.save(data).unwrap();
        ui.switch_account(Some(&other));
        assert!(!ui.answered(&ui.asked_tallies, rom), "RetroFan's answer is dropped");
        assert_eq!(job_account(data, &job, &ui.gen), None, "the worker drops RetroFan's job");
        let (user, gen) = ui.asker().unwrap();
        assert_eq!((user.as_str(), ui.signed_in.as_deref()), ("Other", Some("Captain Other")));
        let now = Job { system: "gba".into(), rom: rom.to_path_buf(), fresh: false, user, gen };
        assert_eq!(job_account(data, &now, &ui.gen).map(|a| a.username), Some("Other".into()));
        assert_eq!(ui.tally(data, "gba", rom).map(|t| t.unlocked), Some(2), "Other's own tally");

        // Other's waiting unlock shows in its list although the name shown is another.
        let list = GameSet {
            game_id: 7,
            hash: "ab".into(),
            updated: 1,
            achievements: vec![snapshot::Trophy { id: 1, ..Default::default() }, snapshot::Trophy { id: 2, ..Default::default() }],
            ..Default::default()
        };
        list.save_for(data, Some("Other"), "gba", rom);
        let mut waiting = pocket_ui::achievements::offline::Pending::load(data, "Other");
        waiting.add(2, "ab", 5, false);
        waiting.save(data);
        assert_eq!(ui.game_set(data, "gba", rom).map(|s| s.unlocked_count()), Some(1));

        // Signed out: nothing of either account.
        ui.switch_account(None);
        assert_eq!((ui.tally(data, "gba", rom), ui.game_set(data, "gba", rom)), (None, None));
    }

    /// After a game, its list is fetched fresh once, however often the lower panel or the card looks again (before, the
    /// mark of a game that ended stayed until the card's numbers were asked, and each answer started the next fetch).
    /// A fetch that couldn't be sent frees the game, and a failed one waits before it is tried again.
    #[test]
    fn a_list_is_fetched_once_after_a_game_and_a_failed_send_frees_it() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let ui = signed_in(dir.path());
        let list = GameSet { game_id: 7, hash: "ab".into(), updated: 900, achievements: vec![snapshot::Trophy::default()], ..Default::default() };
        let sum = Summary { game_id: 7, hash: "ab".into(), total: 1, unlocked: 0, updated: 900, ..Default::default() };
        ui.forget(rom);
        let mut sent = 0;
        for _ in 0..10 {
            if ui.set_due(rom, Some(&list), Some(&sum), 1000, false, || true).is_some() {
                sent += 1;
                // The answer comes (`achievements_event`): the game is free again.
                ui.looking_up_sets.borrow_mut().remove(rom);
                ui.set_fetch.borrow_mut().remove(rom);
            }
        }
        assert_eq!(sent, 1, "one fetch after the game, not one per look");

        let other = Path::new("/roms/gba/Zero.gba");
        assert_eq!(ui.set_due(other, None, None, 1000, false, || true), Some(false));
        assert_eq!(ui.set_fetch(other), Some(SetFetch::Running));
        ui.set_not_sent(other);
        assert!(!ui.looking_up_sets.borrow().contains(other), "not left in flight");
        assert!(matches!(ui.set_fetch(other), Some(SetFetch::Failed(_))));
        assert_eq!(ui.set_due(other, None, None, 1000, false, || true), None, "a failed fetch waits");
        assert_eq!(ui.set_due(other, None, None, 1000, true, || true), Some(true), "the player's Refresh asks at once");
    }

    /// The question about a game's numbers as `App::achievements_refresh` sends it: whether one went out for a look now.
    fn asks(ui: &AchievementsUi, rom: &Path, known: Option<&Summary>) -> bool {
        let due = ui.due(rom, known, 1000, || true).is_some();
        if due {
            let (_, gen) = ui.asker().unwrap();
            ui.asked_tallies.borrow_mut().push_back((rom.to_path_buf(), gen, true));
        }
        due
    }

    /// A pre-play lookup that finishes after the game ended (`forget`) is dropped without re-installing a setback or
    /// clobbering the fresh post-play lookup, while preserving FIFO queue order on both workers.
    #[test]
    fn a_late_answer_after_forget_is_dropped_and_does_not_block_fresh_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/ps2/Tricky.chd");
        let ui = signed_in(dir.path());
        // Case 1: late miss arrives after forget() before the fresh post-play lookup starts.
        assert!(asks(&ui, rom, None));
        ui.forget(rom);
        assert_eq!(ui.take_tally(rom, Err(Miss::Unhashable)), TallyNews::Nothing);
        assert!(!ui.tally_setbacks.borrow().contains_key(rom), "late miss never re-blocks fresh lookup");
        assert!(asks(&ui, rom, None), "fresh lookup still runs after late miss");
        assert!(matches!(ui.take_tally(rom, Ok(tally(4, 1000))), TallyNews::Kept { summary, .. } if summary.unlocked == 4));

        // Case 2: fresh post-play lookup is already queued behind the stale one; FIFO drops #1 and keeps #2.
        let rom2 = Path::new("/roms/ps2/SSX3.chd");
        assert!(asks(&ui, rom2, None));
        ui.forget(rom2);
        assert_eq!(ui.due(rom2, None, 2000, || true), Some(true), "fresh lookup can start while stale job is in flight");
        let (_, gen) = ui.asker().unwrap();
        ui.asked_tallies.borrow_mut().push_back((rom2.to_path_buf(), gen, true));
        assert_eq!(ui.take_tally(rom2, Err(Miss::Unhashable)), TallyNews::Nothing, "stale #1 dropped");
        assert!(ui.looking_up.borrow().contains(rom2), "fresh #2 stays in flight");
        assert!(matches!(ui.take_tally(rom2, Ok(tally(7, 2000))), TallyNews::Kept { summary, .. } if summary.unlocked == 7));
        assert!(!ui.looking_up.borrow().contains(rom2));

        // Case 3: full set worker FIFO invalidation on forget().
        let rom3 = Path::new("/roms/ps2/GT3.chd");
        assert_eq!(ui.set_due(rom3, None, None, 2000, false, || true), Some(false));
        ui.asked_sets.borrow_mut().push_back((rom3.to_path_buf(), gen, true));
        ui.forget(rom3);
        assert_eq!(ui.set_due(rom3, None, None, 2000, false, || true), Some(true));
        ui.asked_sets.borrow_mut().push_back((rom3.to_path_buf(), gen, true));
        assert!(!ui.answered(&ui.asked_sets, rom3), "stale set answer #1 dropped");
        assert!(ui.answered(&ui.asked_sets, rom3), "fresh set answer #2 accepted");
    }

    /// Moves a game's rest `by` into the past, as if that long had gone by.
    fn rested(ui: &AchievementsUi, rom: &Path, by: Duration) {
        let at = Instant::now().checked_sub(by).expect("this computer runs longer than that");
        ui.tally_setbacks.borrow_mut().insert(rom.to_path_buf(), Setback::Unanswered(at));
    }

    /// The shelf looks at its games with every frame. A question that got no answer (offline behind a router, a server
    /// that refuses) rests for `RETRY_AFTER`, then goes out again; an answer ends the rest. Before, nothing was kept of a
    /// failure: every frame asked again and every answer brought the next frame.
    #[test]
    fn a_tally_without_an_answer_rests_before_it_is_asked_again() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/ps2/Tricky.chd");
        let ui = signed_in(dir.path());
        assert!(asks(&ui, rom, None));
        assert_eq!(ui.take_tally(rom, Err(Miss::Unanswered("no connection".into()))), TallyNews::Nothing, "nothing to paint");
        assert!(ui.looking_up.borrow().is_empty(), "not left in flight");
        assert_eq!((0..1000).filter(|_| asks(&ui, rom, None)).count(), 0, "a thousand frames ask nothing");
        assert!(asks(&ui, Path::new("/roms/ps2/Other.chd"), None), "another game is asked as always");

        rested(&ui, rom, RETRY_AFTER);
        assert!(asks(&ui, rom, None), "after the rest: once more");
        assert!(matches!(ui.take_tally(rom, Ok(tally(3, 900))), TallyNews::Kept { line: true, .. }));
        assert!(ui.tally_setbacks.borrow().is_empty(), "answered");

        // Old numbers renewed in vain rest too: they stay on the case meanwhile.
        let old = tally(3, 1);
        let now = 1000 + lookup::FRESH_FOR;
        assert_eq!(ui.due(rom, Some(&old), now, || true), Some(false));
        ui.tally_missed(rom, Setback::Unanswered(Instant::now()));
        assert_eq!(ui.due(rom, Some(&old), now, || true), None);
    }

    /// A file without a hash (a disc image that can't be read, a placeholder of Android's handheld view) is not read again
    /// however long the shelf shows it: only once it was played, or for another account.
    #[test]
    fn a_file_without_a_hash_is_asked_once_until_played_or_another_sign_in() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/ps2/Tricky.chd");
        let mut ui = signed_in(dir.path());
        let miss = |ui: &AchievementsUi| assert_eq!(ui.take_tally(rom, Err(Miss::Unhashable)), TallyNews::Nothing);
        assert!(asks(&ui, rom, None));
        miss(&ui);
        assert_eq!(ui.tally_setbacks.borrow().get(rom), Some(&Setback::Unhashable), "no time after which it is read again");
        assert_eq!((0..1000).filter(|_| asks(&ui, rom, None)).count(), 0);

        ui.forget(rom);
        assert!(asks(&ui, rom, None), "played: a session may have brought its hash");
        miss(&ui);
        assert!(!asks(&ui, rom, None));
        // The game is named by then: its numbers need no hash of the file.
        assert_eq!(ui.due(rom, Some(&tally(3, 1)), 1000 + lookup::FRESH_FOR, || true), Some(false));

        let other = account("Other", "");
        ui.switch_account(Some(&other));
        assert!(ui.tally_setbacks.borrow().is_empty());
        assert!(asks(&ui, rom, None), "another account asks for itself");
    }

    /// The full list rests by the same rules: a file without a hash isn't read again every minute, only when the player
    /// asks (Refresh).
    #[test]
    fn a_list_of_a_file_without_a_hash_is_not_fetched_again_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/ps2/Tricky.chd");
        let ui = signed_in(dir.path());
        ui.set_fetch.borrow_mut().insert(rom.to_path_buf(), SetFetch::Failed(Setback::of(&Miss::Unhashable)));
        assert_eq!(ui.set_due(rom, None, None, 1000, false, || true), None);
        let long_ago = Instant::now().checked_sub(RETRY_AFTER).unwrap();
        ui.set_fetch.borrow_mut().insert(rom.to_path_buf(), SetFetch::Failed(Setback::Unanswered(long_ago)));
        assert_eq!(ui.set_due(rom, None, None, 1000, false, || true), Some(false), "a server that didn't answer is asked again");
        ui.looking_up_sets.borrow_mut().clear();
        ui.set_fetch.borrow_mut().insert(rom.to_path_buf(), SetFetch::Failed(Setback::Unhashable));
        assert_eq!(ui.set_due(rom, None, None, 1000, true, || true), Some(true), "Refresh");
    }

    /// Only numbers that read differently on the case bring a frame; the same ones again are kept without a word.
    #[test]
    fn the_same_numbers_again_change_no_line() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let ui = signed_in(dir.path());
        for (unlocked, updated, changed) in [(3, 900, true), (3, 950, false), (4, 960, true)] {
            ui.forget(rom);
            ui.tallies.borrow_mut().insert(rom.to_path_buf(), (updated > 900).then(|| tally(3, 900)));
            assert!(asks(&ui, rom, None));
            assert!(matches!(ui.take_tally(rom, Ok(tally(unlocked, updated))), TallyNews::Kept { line, .. } if line == changed), "{unlocked} at {updated}");
        }
        assert_eq!(ui.take_tally(rom, Ok(tally(9, 999))), TallyNews::Nothing, "an answer nobody asked for");
    }

    /// Without Wi-Fi the lower panel never says the list is loading: a game with known progress and no list says why the
    /// list isn't there; while a fetch runs it says loading.
    #[test]
    fn without_wifi_the_lower_panel_never_promises_a_list() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let ui = signed_in(dir.path());
        let sum = Summary { game_id: 7, total: 60, unlocked: 12, updated: 900, ..Default::default() };
        assert_eq!(ui.set_due(rom, None, Some(&sum), 1000, false, || false), None);
        assert_eq!(ui.set_fetch(rom), Some(SetFetch::Offline));
        let running = ui.set_fetch(rom) == Some(SetFetch::Running);
        let shown = lower_data(None, Some(sum.clone()), true, running, 1000).expect("the progress stays");
        let words = trophy_browser::lower_waiting_text(&shown).unwrap();
        assert!(!words.contains("Loading"), "{words}");
        assert!(matches!(lower_data(None, Some(sum.clone()), true, true, 1000), Some(LowerTrophiesData::Loading { .. })));
        assert!(lower_data(None, Some(sum), false, false, 1000).is_none(), "signed out: the console desk");
    }

    fn tally(unlocked: u32, updated: u64) -> Summary {
        Summary { game_id: 7, hash: "ab".into(), total: 60, unlocked, updated, ..Default::default() }
    }

    /// The badge while browsing reads the kept tally from memory after its first look: with its file gone it still says
    /// the same (no file read per frame), and nothing is asked for or looked up, however old the numbers are. Signed out,
    /// for a console RetroAchievements doesn't know, without a set or with nothing unlocked: no badge.
    #[test]
    fn the_browse_badge_reads_memory_only_and_never_asks() {
        use pocket_ui::ra_badge::Badge;
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let (rom, mastered, none, empty) = (Path::new("/roms/gba/Fusion.gba"), Path::new("/roms/gba/Zero.gba"), Path::new("/roms/gba/Kirby.gba"), Path::new("/roms/gba/Wars.gba"));
        let ui = signed_in(data);
        // Old numbers (updated at 1): `achievements_line` would ask for them again; the badge never does.
        Summary { total: 40, unlocked: 12, ..tally(12, 1) }.save_for(data, Some("RetroFan"), "gba", rom);
        Summary { total: 40, unlocked: 40, ..tally(40, 1) }.save_for(data, Some("RetroFan"), "gba", mastered);
        Summary { total: 40, unlocked: 0, ..tally(0, 1) }.save_for(data, Some("RetroFan"), "gba", empty);
        assert_eq!(ui.badge(data, "gba", rom), Some(Badge { unlocked: 12, total: 40 }));
        assert!(ui.badge(data, "gba", mastered).is_some_and(Badge::mastered));
        assert_eq!(ui.badge(data, "gba", none), None, "no tally kept");
        assert_eq!(ui.badge(data, "gba", empty), None, "nothing unlocked: never 0/40");
        std::fs::remove_dir_all(data.join("achievements")).unwrap();
        for _ in 0..1000 {
            assert_eq!(ui.badge(data, "gba", rom), Some(Badge { unlocked: 12, total: 40 }), "read from memory");
        }
        assert!(ui.asked_tallies.borrow().is_empty() && ui.looking_up.borrow().is_empty(), "nothing asked while browsing");
        assert!(ui.set_fetch.borrow().is_empty() && ui.asked_sets.borrow().is_empty(), "no list fetched while browsing");
        assert_eq!(ui.badge(data, "nosuchconsole", rom), None, "a console RetroAchievements doesn't know");
        let out = AchievementsUi::load(data);
        assert_eq!(out.badge(data, "gba", rom), None, "signed out");
    }

    /// Without Wi-Fi nothing is asked, whatever else; signed out, Wi-Fi isn't even looked at. On Wi-Fi a game is asked
    /// once (until its answer), fresh numbers are not asked again, and a game that just ended is asked fresh.
    #[test]
    fn games_are_asked_on_wifi_only_once_and_fresh_after_playing() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let looks = Cell::new(0);
        let wifi = |up: bool| {
            let looks = &looks;
            move || {
                looks.set(looks.get() + 1);
                up
            }
        };
        let out = AchievementsUi::load(dir.path());
        assert_eq!(out.due(rom, None, 1000, wifi(true)), None, "signed out");
        assert_eq!(looks.get(), 0, "signed out: Wi-Fi not even asked");

        let ui = signed_in(dir.path());
        assert_eq!(ui.due(rom, None, 1000, wifi(false)), None, "no Wi-Fi: nothing goes out");
        ui.ended.borrow_mut().insert(rom.to_path_buf());
        assert_eq!(ui.due(rom, Some(&tally(3, 0)), 1000, wifi(false)), None, "no Wi-Fi after a game either");
        assert!(ui.ended.borrow().contains(rom), "the game waits to be asked fresh");
        assert!(ui.looking_up.borrow().is_empty());

        let ui = signed_in(dir.path());
        assert_eq!(ui.due(rom, None, 1000, wifi(true)), Some(false));
        assert_eq!(ui.due(rom, None, 1000, wifi(true)), None, "asked already");
        ui.looking_up.borrow_mut().clear();
        assert_eq!(ui.due(rom, Some(&tally(3, 900)), 1000, wifi(true)), None, "fresh numbers stay");
        ui.forget(rom);
        assert_eq!(ui.due(rom, Some(&tally(3, 900)), 1000, wifi(true)), Some(true), "just ended: asked fresh");
        assert!(!ui.ended.borrow().contains(rom));

        // A snapshot's made-up numbers never ask.
        let mut snap = AchievementsUi::load(dir.path());
        snap.make_up("34/60");
        assert_eq!(snap.signed_in.as_deref(), Some("RetroFan"));
        assert_eq!(snap.due(rom, None, 1000, wifi(true)), None);
    }

    /// Offline, the kept tally is the line: read from its file once, kept, and read again after a game.
    #[test]
    fn the_kept_tally_answers_offline_and_after_a_game_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let ui = signed_in(dir.path());
        assert_eq!(ui.tally(dir.path(), "gba", rom), None);
        tally(34, 1).save_for(dir.path(), Some("RetroFan"), "gba", rom);
        assert_eq!(ui.tally(dir.path(), "gba", rom), None, "kept: the file is read once");
        ui.forget(rom);
        let t = ui.tally(dir.path(), "gba", rom).unwrap();
        assert_eq!(case_line::line(&t).as_deref(), Some("34 of 60 achievements · 56%"));
        // pocket-core keeps 35 after the next game; the line follows once the game is over.
        tally(35, 2).save_for(dir.path(), Some("RetroFan"), "gba", rom);
        ui.forget(rom);
        assert_eq!(ui.tally(dir.path(), "gba", rom).unwrap().unlocked, 35);
    }

    /// Back from the Mobile view, whose player kept a newer tally: the card reads the file again instead of its first
    /// look (the handheld view's card kept the old count until it was started again).
    #[test]
    fn a_tally_kept_meanwhile_is_read_again_after_reread() {
        let dir = tempfile::tempdir().unwrap();
        let rom = Path::new("/roms/gba/Fusion.gba");
        let ui = signed_in(dir.path());
        tally(3, 100).save_for(dir.path(), Some("RetroFan"), "gba", rom);
        assert_eq!(ui.tally(dir.path(), "gba", rom).map(|t| t.unlocked), Some(3));
        tally(9, 200).save_for(dir.path(), Some("RetroFan"), "gba", rom);
        assert_eq!(ui.tally(dir.path(), "gba", rom).map(|t| t.unlocked), Some(3), "kept from its first look");
        ui.reread();
        assert_eq!(ui.tally(dir.path(), "gba", rom).map(|t| t.unlocked), Some(9), "the newer tally after the Mobile view");
    }
}
