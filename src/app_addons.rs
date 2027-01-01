//! Settings → System → Add-ons: Pocket Media installed, updated, repaired and removed (Linux only; Android has it built in).
//!
//! Opening the page only looks at the card. The network is asked when the player wants something from it: Install, or Check for
//! updates. Files on the card come first and need no network. Everything that touches the card or the network runs on one thread
//! ([`work`]), one job at a time, and the page shows how far it is. What counts afterwards is read from the card again.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use pocket_ui::device::{no_wifi_chip, wifi_or};
use pocket_ui::addons::catalog::{Package, SignedList, Unfit};
use pocket_ui::addons::channel::Refusal;
use pocket_ui::addons::curl::Curl;
use pocket_ui::addons::install::{Fail, Fetch, Here, Installed, Own, There};
use pocket_ui::addons::remove::{NotRemoved, Removed};
use pocket_ui::addons::state::Trouble;
use pocket_ui::addons::transport::{self, Failure, Fetched, Listed};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::signed_data::PUBLIC_KEY;
use pocket_ui::storage::size_localized;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;
use pocket_ui::type_scale;

use super::{app_media, app_storage, App, SettingsPage, UserEvent, ADDONS_ROW, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD, NU_SMALL};

const NEEDS_WIFI: &str = "Connect to Wi-Fi, or put the add-on files on your card.";
/// The same on a handheld without Wi-Fi (`device::no_wifi_chip`), where no page helps.
const NEEDS_CARD: &str = "This handheld has no Wi-Fi. Put the add-on files on your card.";
const REPAIR: &str = "Pocket Media needs a repair.";
const BLOCKED: &str = "This version has a known problem. Please update it.";
const UNFINISHED: &str = "Removing isn't finished. Try again.";
const CARD_READ: &str = "Your card can't be read right now.";
const DAMAGED: &str = "The download is damaged. Nothing was installed.";
const LATER: &str = "The add-on can't be loaded right now. Please try again later.";
const CHECK_CARD: &str = "Your card needs a check on a computer first.";
const REMOVE_ASK: &str = "Your films, music and places stay. Press A again to remove Pocket Media.";
const NEW: &str = "Pocket Media is ready. You'll find it on Home.";

/// What a press on a row does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Row {
    Open,
    /// Install, update or repair: all one way (`Here::install`).
    Install,
    Check,
    GoBack,
    Remove,
    /// Other pages of Settings, where what stands in the way can be put right.
    Wifi,
    Storage,
    Updates,
    Time,
}

/// What the thread is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Doing {
    /// Reading the card, as the page opens.
    Looking,
    Asking,
    /// (bytes so far, bytes in all).
    Loading(u64, u64),
    Installing,
    GoingBack,
    Removing,
}

impl Doing {
    /// Whether B stops it. Anything else is short and ends by itself: B leaves the page then.
    fn stops(self) -> bool {
        matches!(self, Doing::Asking | Doing::Loading(..) | Doing::Installing)
    }
}

/// What is installed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Now {
    #[default]
    Unknown,
    Nothing,
    Own(Own),
    Repair,
    Unfinished,
    /// The card can't be read, so nothing can be said.
    Unread,
}

/// A line for the player, and the page that helps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Said {
    text: String,
    bad: bool,
    help: Option<Row>,
}

impl Said {
    fn good(text: impl Into<String>) -> Said {
        Said { text: text.into(), bad: false, help: None }
    }

    fn bad(text: impl Into<String>) -> Said {
        Said { text: text.into(), bad: true, help: None }
    }

    fn go(self, row: Row) -> Said {
        Said { help: Some(row), ..self }
    }
}

/// What the card holds, read after every job.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    now: Now,
    /// The files a player put on the card, when they are for this handheld.
    on_card: Option<Package>,
}

#[derive(Debug)]
pub(crate) enum Event {
    Doing(Doing),
    Done { seen: Seen, said: Option<Said>, offer: Option<Package>, list: Option<Listed> },
}

#[derive(Default)]
pub(crate) struct AddonsUi {
    row: usize,
    /// The row whose press is being worked on: the selection stays there.
    from: Option<Row>,
    now: Now,
    on_card: Option<Package>,
    /// What the last list offers beyond the installed version.
    offer: Option<Package>,
    /// The last checked list, for the moment a release replaces it.
    list: Option<Listed>,
    said: Option<Said>,
    /// Remove was pressed once.
    armed: bool,
    doing: Option<(Doing, Instant)>,
    stop: Arc<AtomicBool>,
}

/// What a press asks of the App.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Press {
    Nothing,
    Close,
    Stop,
    Go(Row),
}

impl AddonsUi {
    /// Since when something is being installed or removed: it keeps the handheld awake (`sleep_ctx`).
    pub(crate) fn busy_since(&self) -> Option<Instant> {
        self.doing.map(|(_, since)| since)
    }

    /// A newer version than the installed one, from the last list or from the card.
    fn newer(&self) -> Option<&Package> {
        let Now::Own(own) = &self.now else { return None };
        self.offer.iter().chain(&self.on_card).filter(|p| p.manifest_sha256 != own.sha256 && Some(p.version) > own.version).max_by_key(|p| p.version)
    }

    fn rows(&self, crashed: bool) -> Vec<Row> {
        if self.doing.is_some() {
            return Vec::new();
        }
        let mut rows = match &self.now {
            Now::Unknown => Vec::new(),
            Now::Unread => vec![Row::Check],
            Now::Nothing => vec![Row::Install],
            Now::Repair => vec![Row::Install, Row::Remove],
            Now::Unfinished => vec![Row::Remove],
            Now::Own(own) if own.broken() => vec![Row::Install, Row::Remove],
            Now::Own(own) => {
                let mut rows = Vec::new();
                if !own.blocked {
                    rows.push(Row::Open);
                }
                rows.push(if own.blocked || self.newer().is_some() { Row::Install } else { Row::Check });
                if own.before && (crashed || own.blocked) {
                    rows.push(Row::GoBack);
                }
                rows.push(Row::Remove);
                rows
            }
        };
        // No way to a page this system doesn't have (PaperPlaneOS updates pocket-ui itself).
        if let Some(help) = self.said.as_ref().and_then(|s| s.help).filter(|help| !hidden(*help)) {
            rows.insert(1.min(rows.len()), help);
        }
        rows
    }

    fn label(&self, row: Row) -> String {
        match row {
            Row::Open => "Open".into(),
            Row::Install => match (&self.now, self.newer()) {
                (Now::Own(own), _) if own.broken() => "Install again".into(),
                (Now::Repair, _) => "Install again".into(),
                (Now::Own(_), Some(p)) => format!("Update to {}", p.version),
                (Now::Own(_), None) => "Update".into(),
                _ => "Install".into(),
            },
            Row::Check if self.now == Now::Unread => "Try again".into(),
            Row::Check => "Check for updates".into(),
            Row::GoBack => "Go back to the previous version".into(),
            Row::Remove if self.now == Now::Unfinished => "Try again".into(),
            Row::Remove => "Remove".into(),
            Row::Wifi => "Wi-Fi".into(),
            Row::Storage => app_storage::SETTINGS_NAME.into(),
            Row::Updates => "Updates".into(),
            Row::Time => "Time".into(),
        }
    }

    /// The line under the name: the version, or what it is.
    fn fact(&self) -> String {
        match &self.now {
            Now::Own(Own { version: Some(version), size, .. }) => format!("Version {version}, {}", size_localized(*size)),
            _ => app_media::LINE.into(),
        }
    }

    /// The words at the bottom, and whether they are a warning.
    fn words(&self, crashed: bool) -> (String, bool) {
        if let Some((doing, _)) = self.doing {
            let text = match doing {
                Doing::Looking => "Looking at your card…".into(),
                Doing::Asking => "Looking for the newest version…".into(),
                Doing::Loading(done, all) => format!("Loading: {} of {}.", size_localized(done), size_localized(all)),
                Doing::Installing => "Installing and testing. This takes a moment…".into(),
                Doing::GoingBack | Doing::Removing => "One moment…".into(),
            };
            return (text, false);
        }
        if self.armed {
            return (REMOVE_ASK.into(), true);
        }
        if let Some(said) = &self.said {
            return (said.text.clone(), said.bad);
        }
        match (&self.now, self.rows(crashed).get(self.row)) {
            (Now::Unread, _) => (CARD_READ.into(), true),
            (Now::Repair, _) => (REPAIR.into(), true),
            (Now::Own(own), _) if own.broken() => (REPAIR.into(), true),
            (Now::Unfinished, _) => (UNFINISHED.into(), true),
            (Now::Own(own), Some(Row::Install)) if own.blocked => (BLOCKED.into(), true),
            (_, Some(Row::Install)) => match self.on_card.as_ref().filter(|p| self.now == Now::Nothing || self.newer() == Some(p)) {
                Some(p) => (format!("Found on your card: version {}. No network needed.", p.version), false),
                None => (wifi_or("Downloads it over Wi-Fi. Your own files stay as they are.", "Put the add-on files on your card. Your own files stay as they are.").into(), false),
            },
            (_, Some(Row::Open)) => ("Your films in Roms/Videos and your albums in Roms/Music.".into(), false),
            (_, Some(Row::Check)) => (wifi_or("Looks for a newer version over Wi-Fi.", "Looks for a newer version.").into(), false),
            (_, Some(Row::GoBack)) => ("If the new version keeps stopping, the one before is still here.".into(), false),
            (Now::Own(own), Some(Row::Remove)) => (format!("Frees {}. Your films, music and places stay.", size_localized(own.size)), false),
            _ => (String::new(), false),
        }
    }

    fn press(&mut self, b: Button, crashed: bool) -> Press {
        if let Some((doing, _)) = self.doing {
            return match b {
                b if b != CANCEL => Press::Nothing,
                _ if doing.stops() => Press::Stop,
                _ => Press::Close,
            };
        }
        let rows = self.rows(crashed);
        self.row = self.row.min(rows.len().saturating_sub(1));
        match b {
            b if b == CANCEL => {
                if std::mem::take(&mut self.armed) {
                    return Press::Nothing;
                }
                Press::Close
            }
            Button::Up | Button::Down if !rows.is_empty() => {
                self.armed = false;
                self.row = (self.row + if b == Button::Down { 1 } else { rows.len() - 1 }) % rows.len();
                Press::Nothing
            }
            b if b == CONFIRM => match rows.get(self.row) {
                Some(Row::Remove) if self.now != Now::Unfinished && !self.armed => {
                    self.armed = true;
                    Press::Nothing
                }
                Some(row) => {
                    self.from = Some(*row);
                    Press::Go(*row)
                }
                None => Press::Nothing,
            },
            _ => Press::Nothing,
        }
    }

    /// The keys the hint bar names, in every state of the page.
    fn hints(&self, no_rows: bool) -> &'static [(&'static str, &'static str)] {
        match self.doing {
            Some((doing, _)) if doing.stops() => &[("B", "Stop")],
            Some(_) => &[("B", "Back")],
            None if no_rows => &[("B", "Back")],
            None if self.armed => &[("A", "Remove"), ("B", "Cancel")],
            None => &[("A", "OK"), ("B", "Back")],
        }
    }

    fn done(&mut self, seen: Seen, said: Option<Said>, offer: Option<Package>, list: Option<Listed>) {
        (self.doing, self.armed, self.said) = (None, false, said);
        (self.now, self.on_card) = (seen.now, seen.on_card);
        self.offer = offer.or(self.offer.take());
        self.list = list.or(self.list.take());
        // The selection waits on what comes next: the page that helps, or the update just found. Else it stays.
        let next = self.said.as_ref().and_then(|s| s.help).or(self.newer().is_some().then_some(Row::Install)).or(self.from.take());
        self.row = next.and_then(|row| self.rows(false).iter().position(|r| *r == row)).unwrap_or(0);
    }

    /// Whether the tile belongs on Home. None: that can't be told now, so it stays as it is.
    fn tile(&self) -> Option<bool> {
        match self.now {
            Now::Own(_) => Some(true),
            Now::Nothing | Now::Unfinished => Some(false),
            Now::Unknown | Now::Repair | Now::Unread => None,
        }
    }
}

/// Whether the page `row` leads to is one this system's Settings don't have.
fn hidden(row: Row) -> bool {
    let page = match row { Row::Updates => super::Opens::Updates, Row::Time => super::Opens::Time, _ => return false };
    !super::app_settings_groups::shown(page)
}

/// Nothing on the card, and no network.
fn offline() -> Said {
    if no_wifi_chip() { Said::bad(NEEDS_CARD) } else { Said::bad(NEEDS_WIFI).go(Row::Wifi) }
}

/// What went wrong, in the player's words.
fn said(why: &Fail) -> Said {
    match why {
        Fail::Trouble(Trouble::Repair) => Said::bad(REPAIR),
        Fail::Trouble(Trouble::CheckCard) => Said::bad(CHECK_CARD),
        Fail::Trouble(Trouble::Busy) => Said::bad("Something is still busy. Please try again in a moment."),
        Fail::Trouble(Trouble::Card(_)) | Fail::Card(_) | Fail::Refused(Refusal::NotSaved | Refusal::Repair) | Fail::Download(Failure::Card) => Said::bad(CARD_READ),
        Fail::Refused(Refusal::Blocked) => Said::bad(BLOCKED),
        Fail::Refused(Refusal::Older | Refusal::Changed | Refusal::ForgetsBlocked) => Said::bad("You already had a newer list of add-ons. Please try again later."),
        Fail::Unfit(Unfit::App) => Said::bad("Needs pocket-ui 1.1 or newer.").go(Row::Updates),
        Fail::Unfit(_) => Said::bad("Pocket Media can't play on this device yet."),
        Fail::NoSpace { need, free: Some(free) } => Said::bad(format!("Not enough room: it needs {} and {} is free.", size_localized(*need), size_localized(*free))).go(Row::Storage),
        Fail::NoSpace { free: None, .. } | Fail::Full => Said::bad("Your card is full. Nothing was installed.").go(Row::Storage),
        Fail::Download(Failure::Unreachable) if no_wifi_chip() => Said::bad(LATER),
        Fail::Download(Failure::Unreachable) => Said::bad("The server can't be reached. Please check your Wi-Fi.").go(Row::Wifi),
        Fail::Download(Failure::Certificate) => Said::bad("No secure connection. Please check your clock.").go(Row::Time),
        Fail::Download(Failure::Broke) => Said::bad("The connection broke. Install goes on where it stopped."),
        Fail::Download(Failure::Damaged) | Fail::Damaged => Said::bad(DAMAGED),
        Fail::Stopped | Fail::Download(Failure::Stopped) => Said::good("Stopped. Install goes on where it stopped."),
        Fail::Download(_) => Said::bad(LATER),
        Fail::SelfTest(_) => Said::bad("This version doesn't work on your device. Nothing was changed."),
        Fail::NoSelfTest(_) => Said::bad("It couldn't be tested just now. Please try again."),
        Fail::UnsafeCard => Said::bad("This card can't be updated safely."),
        Fail::NotInstalled => Said::bad("Pocket Media isn't installed."),
    }
}

fn removed(done: Result<Removed, NotRemoved>) -> Said {
    match done {
        Ok(Removed { check_card: true, .. }) => Said::bad("Pocket Media is removed. Please check your card on a computer."),
        Ok(Removed { left: 0, .. }) => Said::good("Pocket Media is removed."),
        Ok(Removed { left: 1, .. }) => Said::good("Pocket Media is removed. 1 file we don't recognise was left in addons/pocket-media."),
        Ok(Removed { left, .. }) => Said::good(format!("Pocket Media is removed. {left} files we don't recognise were left in addons/pocket-media.")),
        Err(NotRemoved::Nothing(Trouble::Busy)) => said(&Fail::Trouble(Trouble::Busy)),
        Err(NotRemoved::Nothing(_)) => Said::bad("Couldn't remove Pocket Media. Please try again."),
        Err(NotRemoved::Unfinished(_)) => Said::bad(UNFINISHED),
    }
}

/// Everything the thread needs, so that a test can put a card and a network of its own under it.
struct Bench<'a> {
    here: Here<'a>,
    key: [u8; 32],
    /// Where a player's files may lie (`update::card::places`).
    places: Vec<PathBuf>,
    wire: &'a dyn transport::Wire,
    online: bool,
    stop: &'a AtomicBool,
    tell: &'a dyn Fn(Doing),
}

impl Bench<'_> {
    /// Hears every byte, and says so at every hundredth.
    fn loading<'p>(&'p self, all: u64) -> impl Fn(u64) + 'p {
        let last = Cell::new(u64::MAX);
        move |done| {
            let part = done * 100 / all.max(1);
            if last.replace(part) != part {
                (self.tell)(Doing::Loading(done, all));
            }
        }
    }

    fn list(&self, kept: Option<&Listed>) -> Result<Listed, Fail> {
        (self.tell)(Doing::Asking);
        match transport::fetch_list(self.wire, &self.key, kept, self.stop).map_err(Fail::Download)? {
            Fetched::New(listed) | Fetched::Kept(listed) => Ok(listed),
        }
    }

    fn put(&self, list: &SignedList, repair: bool, load: &dyn Fn(&Package, &Path) -> Result<std::fs::File, Failure>) -> Result<Installed, Fail> {
        let mut fetch = |package: &Package, folder: &Path| {
            let file = load(package, folder)?;
            (self.tell)(Doing::Installing);
            Ok(file)
        };
        (self.tell)(Doing::Installing);
        self.here.install(list, repair, &mut fetch as &mut Fetch, self.stop)
    }

    /// From the card if its files are the right ones, else over the network.
    fn install(&self, repair: bool, kept: Option<&Listed>) -> (Result<Installed, Fail>, Option<Listed>) {
        let mut card = None;
        if let Some(list) = transport::list_on_card(&self.places, &self.key) {
            let copy = |p: &Package, folder: &Path| transport::copy_from_card(p, &self.places, folder, self.stop, &self.loading(p.size));
            match self.put(&list, repair, &copy) {
                // Older or incomplete files on the card don't stand in the way of the network.
                Err(why @ (Fail::Refused(_) | Fail::Unfit(_) | Fail::Damaged | Fail::Download(Failure::Missing | Failure::Damaged))) => card = Some(why),
                done => return (done, None),
            }
        }
        if !self.online {
            return (Err(card.unwrap_or(Fail::Download(Failure::Unreachable))), None);
        }
        let listed = match self.list(kept) {
            Ok(listed) => listed,
            Err(why) => return (Err(why), None),
        };
        let load = |p: &Package, folder: &Path| transport::download(self.wire, p, folder, self.stop, &self.loading(p.size));
        (self.put(&listed.list, repair, &load), Some(listed))
    }

    fn seen(&self) -> Seen {
        let now = match self.here.there() {
            Ok(There::Nothing) => Now::Nothing,
            Ok(There::Unfinished) => Now::Unfinished,
            Ok(There::Installed(own)) => Now::Own(own),
            Err(Fail::Trouble(Trouble::Repair)) => Now::Repair,
            Err(why) => {
                eprintln!("addons: the card can't be read: {why:?}");
                Now::Unread
            }
        };
        let on_card = transport::list_on_card(&self.places, &self.key).and_then(|l| self.here.offered(&l).ok());
        let whole = |p: &Package| self.places.iter().any(|dir| std::fs::metadata(dir.join(p.file_name())).is_ok_and(|m| m.is_file() && m.len() == p.size));
        Seen { now, on_card: on_card.filter(whole) }
    }

    /// One job from its start to what the card holds after it. `job` None: the page opens.
    fn work(&self, job: Option<Row>, repair: bool, kept: Option<&Listed>) -> Event {
        let (mut offer, mut list) = (None, None);
        let said = match job {
            None => match self.here.tidy() {
                // A card that needs a repair says so by itself.
                Ok(_) | Err(Fail::Trouble(Trouble::Repair | Trouble::Busy)) => None,
                Err(why) => {
                    eprintln!("addons: not tidied up: {why:?}");
                    matches!(why, Fail::Trouble(Trouble::CheckCard) | Fail::UnsafeCard).then(|| said(&why))
                }
            },
            Some(Row::Install) => {
                let (done, listed) = self.install(repair, kept);
                list = listed;
                Some(match done {
                    Ok(_) => Said::good(NEW),
                    Err(Fail::Download(Failure::Unreachable)) if !self.online => offline(),
                    Err(why) => { eprintln!("addons: not installed: {why:?}"); said(&why) }
                })
            }
            Some(Row::Check) if !self.online => Some(offline()),
            Some(Row::Check) => {
                let found = self.list(kept).and_then(|l| { let p = self.here.look(&l.list); list = Some(l); p });
                match found {
                    Ok(package) => {
                        let newest = matches!(self.here.there(), Ok(There::Installed(own)) if Some(package.version) <= own.version);
                        let text = if newest { "You have the newest version.".to_string() } else { format!("New: version {}, {}.", package.version, size_localized(package.size)) };
                        offer = Some(package);
                        Some(Said::good(text))
                    }
                    Err(why) => { eprintln!("addons: no list: {why:?}"); Some(said(&why)) }
                }
            }
            Some(Row::GoBack) => {
                (self.tell)(Doing::GoingBack);
                Some(match self.here.go_back() {
                    Ok(()) => Said::good("The previous version is back."),
                    Err(why) => { eprintln!("addons: not gone back: {why:?}"); said(&why) }
                })
            }
            Some(Row::Remove) => {
                (self.tell)(Doing::Removing);
                let done = self.here.remove();
                if let Err(why) = &done {
                    eprintln!("addons: not removed: {why:?}");
                }
                Some(removed(done))
            }
            Some(Row::Open | Row::Wifi | Row::Storage | Row::Updates | Row::Time) => None,
        };
        Event::Done { seen: self.seen(), said, offer, list }
    }
}

impl App {
    pub(crate) fn open_addons(&mut self) -> Option<SettingsPage> {
        if self.addons.doing.is_none() {
            (self.addons.row, self.addons.from, self.addons.armed, self.addons.said) = (0, None, false, None);
            self.addons_work(None);
        }
        Some(SettingsPage::Addons)
    }

    fn addons_work(&mut self, job: Option<Row>) {
        let ui = &mut self.addons;
        let repair = match &ui.now { Now::Repair => true, Now::Own(own) => own.broken(), _ => false };
        ui.doing = Some((if job.is_none() { Doing::Looking } else { Doing::Asking }, Instant::now()));
        (ui.stop, ui.said, ui.armed) = (Arc::default(), None, false);
        let (data, proxy, stop, kept) = (self.data_dir.clone(), self.proxy.clone(), ui.stop.clone(), ui.list.clone());
        let started = std::thread::Builder::new().name("addons".into()).spawn(move || {
            let tell = |doing| { let _ = proxy.send_event(UserEvent::Addons(Event::Doing(doing))); };
            let bench = Bench {
                here: Here::new(&data, super::app_media_linux::program()),
                key: PUBLIC_KEY,
                places: pocket_ui::update::card::places(),
                wire: &Curl::default(),
                online: pocket_ui::wifi::ip_now().is_some(),
                stop: &stop,
                tell: &tell,
            };
            let done = bench.work(job, repair, kept.as_ref());
            let _ = proxy.send_event(UserEvent::Addons(done));
        });
        if started.is_err() {
            self.addons.done(Seen::default(), Some(said(&Fail::Trouble(Trouble::Busy))), None, None);
        }
    }

    pub(crate) fn addons_event(&mut self, event: Event) {
        match event {
            Event::Doing(doing) => {
                if let Some((now, _)) = &mut self.addons.doing {
                    *now = doing;
                }
            }
            Event::Done { seen, said, offer, list } => {
                self.addons.done(seen, said, offer, list);
                // The tile follows what is on the card, and only once that is certain.
                if let Some(on) = self.addons.tile().filter(|on| *on != self.media.settings.on) {
                    self.media.settings.on = on;
                    self.save_settings();
                    // Home has its tile, or has lost it, at once: this page may be left already. The highlight stays on its item.
                    self.rebuild_after_favorites_change();
                }
                if self.settings_page != Some(SettingsPage::Addons) {
                    if let Some(said) = &self.addons.said {
                        self.toast = Some((pocket_ui::i18n::tr(&said.text), Instant::now()));
                    }
                }
            }
        }
        self.request_redraw();
    }

    /// The new version keeps ending over different files.
    fn addons_crashed(&self) -> bool {
        matches!(&self.addons.now, Now::Own(own) if super::app_media_linux::died_twice(&own.sha256))
    }

    pub(crate) fn addons_input(&mut self, b: Button) -> Option<SettingsPage> {
        let crashed = self.addons_crashed();
        let go = match self.addons.press(b, crashed) {
            Press::Close => return Some(super::settings_back(ADDONS_ROW)),
            Press::Stop => {
                self.addons.stop.store(true, Ordering::Relaxed);
                return Some(SettingsPage::Addons);
            }
            Press::Nothing => return Some(SettingsPage::Addons),
            Press::Go(row) => row,
        };
        match go {
            Row::Open => {
                self.media_open();
                return self.settings_page;
            }
            // These open over this page or lead to one of their own.
            Row::Wifi | Row::Storage | Row::Updates | Row::Time => {
                let row = super::settings_row(&self.addons.label(go));
                return self.activate_settings_row(row, SettingsPage::Addons);
            }
            // The card couldn't be read: that is looked at again, not the network.
            Row::Check if self.addons.now == Now::Unread => self.addons_work(None),
            job => self.addons_work(Some(job)),
        }
        Some(SettingsPage::Addons)
    }

    /// What moves on the page: a change is what the menu sounds answer.
    pub(crate) fn addons_mark(&self) -> impl std::hash::Hash {
        (self.addons.row, self.addons.armed, self.addons.doing.is_some())
    }

    pub(crate) fn paint_addons(&mut self, c: &mut Canvas) {
        c.clear(pal().void);
        self.sheet_header(c, ADDONS_ROW);
        let (left, right) = (NU_PAD + NU_BTN_PAD, c.w - NU_PAD - NU_BTN_PAD);
        let hints_top = pocket_ui::kit::hint_bar_top(c.h);
        let crashed = self.addons_crashed();
        let rows = self.addons.rows(crashed);
        self.addons.row = self.addons.row.min(rows.len().saturating_sub(1));
        let sel = self.addons.row;

        let mut y = pocket_ui::kit::header_bottom(c.h) + type_scale::line(37, 12);
        let name = self.text.fit(Face::Title, 37, app_media::NAME, right - left);
        self.text.draw(c, Face::Title, 37, left, y, pal().chalk, &name);
        y += type_scale::line(NU_SMALL, 12);
        let fact = self.text.fit(Face::Body, NU_SMALL, &self.addons.fact(), right - left);
        self.text.draw(c, Face::Body, NU_SMALL, left, y, pal().dust, &fact);
        let top = y + type_scale::line(NU_SMALL, 4);

        // The words keep their own place over the hint bar, so that they never cover a row.
        let (words, bad) = self.addons.words(crashed);
        let line_h = type_scale::line(NU_SMALL, 8);
        let lines = if words.is_empty() { Vec::new() } else { self.text.wrap_prose_at_most(Face::Body, NU_SMALL, &words, right - left, 3) };
        let bottom = hints_top - 16;
        let words_top = bottom - line_h * lines.len() as i32;
        for (i, l) in lines.iter().enumerate() {
            let y = words_top + line_h * i as i32 + line_h / 2 + type_scale::mid(NU_SMALL);
            self.text.draw(c, Face::Body, NU_SMALL, left, y, if bad { pal().alert } else { pal().text }, l);
        }

        if let Some((Doing::Loading(done, all), _)) = self.addons.doing {
            let (w, h) = (right - left, if pocket_ui::retro::on() { 6 } else { 8 });
            let (filled, y) = ((w as u64 * done.min(all) / all.max(1)) as i32, words_top - h - 16);
            if pocket_ui::retro::on() {
                c.rect(left, y, w, h, pal().band);
                c.rect(left, y, filled, h, pal().amber);
            } else {
                c.round_rect(left, y, w, h, h / 2, pal().band);
                c.round_rect(left, y, filled.max(h), h, h / 2, pal().amber);
            }
        }

        let (row_h, gap) = (pocket_ui::kit::chrome(type_scale::row(66, 36), c.h), pocket_ui::kit::chrome(8, c.h));
        let visible = ((words_top - 8 - top + gap) / (row_h + gap)).max(1) as usize;
        let first = super::window_start(sel, visible, rows.len());
        for (n, row) in rows.iter().enumerate().skip(first).take(visible) {
            let y = top + (n - first) as i32 * (row_h + gap);
            if n == sel {
                pocket_ui::kit::selection(c, left, y, right - left, row_h);
            }
            let label = self.addons.label(*row);
            let label = self.text.fit(Face::Body, 36, &label, right - left - 2 * NU_BTN_PAD);
            self.text.draw(c, Face::Body, 36, left + NU_BTN_PAD, y + row_h / 2 + type_scale::mid(36), if n == sel { pal().ink } else { pal().text }, &label);
            self.hits.row(Area::new(left, y, right - left, row_h), n);
        }
        self.hits.list(sel, rows.len(), first as f32, (row_h + gap) as f32);

        self.nu_hints(c, self.addons.hints(rows.is_empty()));
    }

    /// `--snapshot addons-home-check` (tests/settings_pages.rs): what Home shows when an installation and then a removal end while it is
    /// open.
    pub(crate) fn addons_home_check(&mut self) {
        (self.screen, self.settings_page, self.media.settings.on) = (super::Screen::Home, None, false);
        self.rebuild();
        self.sel = self.items.len().saturating_sub(1);
        let own = Own { version: None, size: 1, sha256: "a".repeat(64), failed: false, blocked: false, before: false };
        let on = self.items.get(self.sel).copied();
        for now in [Now::Own(own), Now::Nothing] {
            self.addons_event(Event::Done { seen: Seen { now, on_card: None }, said: None, offer: None, list: None });
            println!("addons-home tile={} same_item={}", self.items.contains(&super::Item::Media), self.items.get(self.sel).copied() == on);
        }
    }

    /// `--snapshot addons[:<state>][:<row>]`, with a made-up card.
    pub(crate) fn addons_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("addons").filter(|r| r.is_empty() || r.starts_with(':')) else { return false };
        let own = Own { version: Some(pocket_ui::addons::catalog::Version(1, 0, 0)), size: 11_800_000, sha256: "a".repeat(64), failed: false, blocked: false, before: false };
        let ui = &mut self.addons;
        *ui = AddonsUi { now: Now::Own(own.clone()), ..Default::default() };
        for part in rest.split(':').filter(|p| !p.is_empty()) {
            match part {
                "none" => ui.now = Now::Nothing,
                "blocked" => ui.now = Now::Own(Own { blocked: true, before: true, ..own.clone() }),
                "repair" => ui.now = Now::Repair,
                "unfinished" => ui.now = Now::Unfinished,
                "unread" => ui.now = Now::Unread,
                "looking" => ui.doing = Some((Doing::Looking, Instant::now())),
                "loading" => (ui.now, ui.doing) = (Now::Nothing, Some((Doing::Loading(3_100_000, 5_200_000), Instant::now()))),
                "installing" => (ui.now, ui.doing) = (Now::Nothing, Some((Doing::Installing, Instant::now()))),
                "offline" => (ui.now, ui.said) = (Now::Nothing, Some(offline())),
                "room" => (ui.now, ui.said) = (Now::Nothing, Some(said(&Fail::NoSpace { need: 51_400_000, free: Some(12_300_000) }))),
                "damaged" => (ui.now, ui.said) = (Now::Nothing, Some(Said::bad(DAMAGED))),
                "ready" => ui.said = Some(Said::good(NEW)),
                "left" => (ui.now, ui.said) = (Now::Nothing, Some(removed(Ok(Removed { left: 1, check_card: false })))),
                "ask" => (ui.row, ui.armed) = (2, true),
                n => ui.row = n.parse().unwrap_or(0),
            }
        }
        self.settings_page = Some(SettingsPage::Addons);
        true
    }
}

#[cfg(test)]
#[path = "app_addons_tests.rs"]
mod tests;
