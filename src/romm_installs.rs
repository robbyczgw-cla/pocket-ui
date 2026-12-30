//! Install from RomM's web page: RomM (5.4 and newer) can send one of its games to a paired Pocket ("Install on device"
//! on a game's page). The Pocket says it takes such installs, asks RomM now and then for the ones waiting, downloads the
//! oldest the same way a start downloads a RomM game ([`romm::download_installed`]: free space first, parts in the
//! hidden folder, one rename into place) and tells RomM how it ended. docs/ROMM.md "Install from RomM".
//!
//! RomM's side (`/api/devices/{device_id}/…`, scopes `devices.read`, `devices.write`, `roms.read`):
//! * `GET /api/devices/{id}` and `PUT /api/devices/{id}` with `{"capabilities": {"remote_install": true}}`: only a device
//!   with that flag is offered on RomM's page ([`advertise`], once per pairing and start, a write only when it is missing).
//! * `POST /api/devices/{id}/installs/claim`: takes every waiting request and answers all this device holds taken, oldest
//!   first ([`claim`]). Only a token bound to this device may claim (a pairing by QR code is). Each claim also shows the
//!   Pocket as online on RomM's page for 90 s, so the App asks a little more often than that.
//! * `PUT /api/devices/{id}/installs/{request_id}` with `{"status": "done" | "already_installed" | "failed", "reason"}`
//!   ends a taken request ([`report`]); RomM tells the player in its notifications.
//!
//! A server without installs (older than 5.4, or turned off there) answers 404 or 405, a pairing that may not claim 403:
//! [`Step::Off`], and the App stops asking until the next pairing or start. A request whose download broke off (Wi-Fi gone,
//! a game started) stays taken on RomM: the next claim gives it again and the download goes on from its part. After
//! [`MAX_TRIES`] such tries, or a failure that won't go away by trying again (no room, RomM lost the file), it ends as
//! failed and its part is removed. A half download is never where the shelf looks: only the finished file is renamed
//! into place.
//!
//! Everything here blocks: a worker's job (`app_romm_installs`), never the UI thread.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;

use crate::library::SysInfo;
use crate::romm::{self, Catalog, Entry, Failure, Net, Progress};

/// The flag in RomM's device record that offers this Pocket for installs from RomM's web page.
pub const CAPABILITY: &str = "remote_install";
/// Tries of one request that broke off (no answer, the connection broke, a server error) before it ends as failed.
pub const MAX_TRIES: u32 = 3;
/// RomM keeps at most this many characters of a reason.
const REASON_MAX: usize = 500;

/// A request as RomM answers it (`InstallRequestSchema`): the fields the Pocket needs.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Request {
    pub id: String,
    pub rom_id: u64,
    #[serde(default)]
    pub file_ids: Vec<u64>,
    #[serde(default)]
    pub status: String,
}

/// How a request ended, as the Pocket tells RomM.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    Done,
    AlreadyInstalled,
    Failed,
}

impl Report {
    pub fn code(self) -> &'static str {
        match self {
            Report::Done => "done",
            Report::AlreadyInstalled => "already_installed",
            Report::Failed => "failed",
        }
    }
}

/// Why a question to RomM got no use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// This server (or this pairing) has no installs from its web page: stop asking.
    NotHere(u16),
    /// No answer, or one to try again later.
    Later(Failure),
}

/// A status that says installs aren't here for this Pocket: RomM older than 5.4 has no such address (404, 405), a server
/// with installs turned off answers 404, a pairing that may not claim 403, a revoked token 401.
fn not_here(status: u16) -> bool {
    matches!(status, 401 | 403 | 404 | 405 | 501)
}

fn refused(a: &romm::Answer) -> Refused {
    if not_here(a.status) {
        Refused::NotHere(a.status)
    } else {
        Refused::Later(a.failure().unwrap_or(Failure::NotRomm))
    }
}

fn device_url(server: &str, device_id: &str, tail: &str) -> String {
    format!("{server}/api/devices/{}{tail}", romm::encode_segment(device_id))
}

#[derive(Deserialize)]
struct DeviceJson {
    #[serde(default)]
    capabilities: Option<HashMap<String, bool>>,
}

/// Makes sure RomM's record of this Pocket offers it for installs: a write only when the flag is missing, keeping any
/// other flags the record has.
pub fn advertise(net: &dyn Net, server: &str, token: &str, device_id: &str) -> Result<(), Refused> {
    let url = device_url(server, device_id, "");
    let a = net.call("GET", &url, Some(token), None);
    if !(200..300).contains(&a.status) {
        return Err(refused(&a));
    }
    let mut caps = serde_json::from_slice::<DeviceJson>(&a.body).map_err(|_| Refused::Later(Failure::NotRomm))?.capabilities.unwrap_or_default();
    if caps.get(CAPABILITY) == Some(&true) {
        return Ok(());
    }
    caps.insert(CAPABILITY.to_string(), true);
    let body = serde_json::json!({ "capabilities": caps }).to_string();
    let a = net.call("PUT", &url, Some(token), Some(&body));
    if (200..300).contains(&a.status) {
        Ok(())
    } else {
        Err(refused(&a))
    }
}

/// Takes the waiting requests: every request this Pocket holds taken, oldest first.
pub fn claim(net: &dyn Net, server: &str, token: &str, device_id: &str) -> Result<Vec<Request>, Refused> {
    let a = net.call("POST", &device_url(server, device_id, "/installs/claim"), Some(token), None);
    if !(200..300).contains(&a.status) {
        return Err(refused(&a));
    }
    serde_json::from_slice(&a.body).map_err(|_| Refused::Later(Failure::NotRomm))
}

/// Ends a taken request. True when RomM has the outcome, or the request is no more (cancelled on RomM's page, run out:
/// 404, 409), so there is nothing left to tell.
pub fn report(net: &dyn Net, server: &str, token: &str, device_id: &str, request_id: &str, outcome: Report, reason: Option<&str>) -> bool {
    let reason: Option<String> = reason.map(|r| r.chars().take(REASON_MAX).collect());
    let body = serde_json::json!({ "status": outcome.code(), "reason": reason }).to_string();
    let url = device_url(server, device_id, &format!("/installs/{}", romm::encode_segment(request_id)));
    let status = net.call("PUT", &url, Some(token), Some(&body)).status;
    (200..300).contains(&status) || matches!(status, 404 | 409)
}

#[derive(Deserialize)]
struct RomPlatform {
    #[serde(default)]
    platform_slug: String,
    #[serde(default)]
    platform_fs_slug: String,
    #[serde(default)]
    platform_display_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    fs_name: String,
}

/// Why a request can't be installed here, for RomM's notification (RomM shows it as it is).
fn reason_for(f: &Failure) -> String {
    match f {
        Failure::NoRoom(need) => format!("Not enough free space on the card: {} more is needed.", crate::storage_space::size(*need)),
        Failure::Gone => "RomM no longer has this game's file.".into(),
        Failure::WrongSize => "The download came out the wrong size.".into(),
        Failure::CantWrite => "The game can't be written to the card.".into(),
        Failure::NoAccess => "This account may not download the game.".into(),
        Failure::Server(code) => format!("RomM answered with an error ({code})."),
        Failure::Unreachable | Failure::NoTool | Failure::UnknownName | Failure::Untrusted | Failure::Broke | Failure::Stopped => "The download kept breaking off.".into(),
        _ => "The download didn't work.".into(),
    }
}

/// What a pass needs: the pairing, this Pocket's systems, the list, and what the App remembers of earlier passes.
pub struct Job {
    pub server: String,
    pub token: String,
    pub device_id: String,
    pub systems: Vec<SysInfo>,
    pub catalog: Option<Arc<Catalog>>,
    /// Check RomM's record of this Pocket first ([`advertise`]).
    pub advertise: bool,
    /// Tries so far of requests that broke off, by request id.
    pub tries: HashMap<String, u32>,
    /// Requests that ended here but RomM didn't hear of yet (no answer then), by request id.
    pub unreported: HashMap<String, Report>,
}

/// A game that landed on the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Landed {
    pub entry: Entry,
    /// RomM's MD5s of its files, as the list keeps them.
    pub md5s: Vec<(String, String)>,
    /// Where it is (the start file of a game in a folder).
    pub path: PathBuf,
    /// The list has the game already (else the App reads it again, so the shelf shows RomM's name and saves sync).
    pub listed: bool,
}

/// A request that ended.
#[derive(Clone, Debug, PartialEq)]
pub struct Ended {
    pub request: String,
    /// The game's name ("" when not known).
    pub name: String,
    pub report: Report,
    /// The reason RomM was given.
    pub reason: Option<String>,
    /// RomM has the outcome (else it is told with the next pass).
    pub reported: bool,
    /// More requests wait: the next pass may come soon.
    pub more: bool,
    pub landed: Option<Landed>,
}

/// What a pass did.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The server or the pairing has no installs from RomM's web page: stop asking (the status, for the log).
    Off(u16),
    /// Nothing waits.
    Nothing,
    /// No answer from RomM: ask again next time.
    Wait(Failure),
    /// The oldest request broke off and stays taken; its part stays for the next try.
    Later { request: String, name: String, why: Failure },
    Ended(Ended),
}

/// A pass and whether RomM's record of this Pocket is known to offer it now.
#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub advertised: bool,
    pub step: Step,
}

/// The list entry for a request: from the list, else from RomM's page of that one game. Err: why it can't be installed
/// here (a reason for RomM), or `Ok(Err(..))`: no answer, try again.
fn entry_for(net: &dyn Net, job: &Job, rom_id: u64) -> Result<Result<(Entry, Vec<(String, String)>, bool), Failure>, (String, String)> {
    if let Some(cat) = &job.catalog {
        if let Some(e) = cat.games.iter().find(|e| e.id == rom_id) {
            return Ok(Ok((e.clone(), cat.md5s.get(&rom_id).cloned().unwrap_or_default(), true)));
        }
    }
    let a = net.call("GET", &format!("{}/api/roms/{rom_id}", job.server), Some(&job.token), None);
    match a.status {
        200..=299 => {}
        404 => return Err((String::new(), reason_for(&Failure::Gone))),
        _ => return Ok(Err(a.failure().unwrap_or(Failure::NotRomm))),
    }
    let Ok(p) = serde_json::from_slice::<RomPlatform>(&a.body) else { return Ok(Err(Failure::NotRomm)) };
    let name = p.name.clone().filter(|n| !n.trim().is_empty()).unwrap_or_else(|| p.fs_name.clone());
    let Some(system) = romm::system_for(&p.platform_slug, &p.platform_fs_slug, &p.platform_display_name, &job.systems) else {
        let platform = if p.platform_display_name.is_empty() { p.platform_slug.clone() } else { p.platform_display_name.clone() };
        return Err((name, format!("This handheld has no system for {platform}.")));
    };
    let Some(sys) = job.systems.iter().find(|s| s.id == system) else { return Err((name, "This handheld has no folder for this system.".into())) };
    match romm::entry_from_json(&a.body, sys) {
        Some((e, md5s)) => Ok(Ok((e, md5s, false))),
        None => Err((name, "This handheld can't start this game's files.".into())),
    }
}

/// The game is on the card already: at its place, or a file or folder of the same name in any case of letters (as
/// `romm::shelf_games` takes a game on the card for RomM's).
fn on_card(dir: &Path, entry: &Entry, dest: &Path) -> bool {
    if dest.exists() {
        return true;
    }
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|f| f.file_name().to_str().is_some_and(|n| n.eq_ignore_ascii_case(&entry.file)))
}

/// Removes what a failed download left of `entry` in `dir`'s hidden folder (only that folder, never through a link).
fn drop_parts(dir: &Path, entry: &Entry) {
    let parts = dir.join(romm::PARTS_DIR);
    let mine = parts.join(entry.id.to_string());
    if mine.symlink_metadata().is_ok_and(|m| m.is_dir()) && parts.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        let _ = std::fs::remove_dir_all(&mine);
        let _ = std::fs::remove_dir(&parts);
    }
}

/// One pass: RomM's record first when asked, then the claim, then the oldest request downloaded and reported. `progress`
/// shows the download; its `stop` ends it (a game starts) and the request stays for the next pass.
pub fn pass(net: &dyn Net, job: &Job, progress: &Progress) -> Pass {
    let mut advertised = false;
    let step = 'step: {
        if job.advertise {
            match advertise(net, &job.server, &job.token, &job.device_id) {
                Ok(()) => advertised = true,
                Err(Refused::NotHere(s)) => break 'step Step::Off(s),
                Err(Refused::Later(f)) => break 'step Step::Wait(f),
            }
        }
        let taken = match claim(net, &job.server, &job.token, &job.device_id) {
            Ok(t) => t,
            Err(Refused::NotHere(s)) => break 'step Step::Off(s),
            Err(Refused::Later(f)) => break 'step Step::Wait(f),
        };
        let Some(req) = taken.first() else { break 'step Step::Nothing };
        let more = taken.len() > 1;
        let ended = |name: String, report: Report, reason: Option<String>, landed: Option<Landed>| {
            let reported = self::report(net, &job.server, &job.token, &job.device_id, &req.id, report, reason.as_deref());
            Step::Ended(Ended { request: req.id.clone(), name, report, reason, reported, more, landed })
        };
        let listed_name = || job.catalog.as_ref().and_then(|c| c.games.iter().find(|e| e.id == req.rom_id)).map(|e| e.name.clone()).unwrap_or_default();
        // Ended here before, but RomM didn't hear of it: tell it now.
        if let Some(r) = job.unreported.get(&req.id) {
            break 'step ended(listed_name(), *r, None, None);
        }
        let tries = job.tries.get(&req.id).copied().unwrap_or(0);
        let (entry, md5s, listed) = match entry_for(net, job, req.rom_id) {
            Ok(Ok(found)) => found,
            Ok(Err(why)) if tries + 1 < MAX_TRIES => break 'step Step::Later { request: req.id.clone(), name: listed_name(), why },
            Ok(Err(why)) => break 'step ended(listed_name(), Report::Failed, Some(reason_for(&why)), None),
            Err((name, reason)) => break 'step ended(name, Report::Failed, Some(reason), None),
        };
        let Some(dir) = job.systems.iter().find(|s| s.id == entry.system).map(|s| s.path.clone()) else {
            break 'step ended(entry.name.clone(), Report::Failed, Some("This handheld has no folder for this system.".into()), None);
        };
        let dest = entry.path_in(&dir);
        if on_card(&dir, &entry, &dest) {
            break 'step ended(entry.name.clone(), Report::AlreadyInstalled, None, None);
        }
        if std::fs::create_dir_all(&dir).is_err() {
            break 'step ended(entry.name.clone(), Report::Failed, Some(reason_for(&Failure::CantWrite)), None);
        }
        println!("romm: installing {} for RomM's request ({} bytes)", entry.file, entry.size);
        match romm::download_installed(net, &job.server, &job.token, &entry, &md5s, &dest, progress) {
            Ok(true) => {
                let name = entry.name.clone();
                ended(name, Report::Done, None, Some(Landed { entry, md5s, path: dest, listed }))
            }
            Ok(false) => ended(entry.name.clone(), Report::AlreadyInstalled, None, None),
            Err(Failure::SignedOut) => Step::Off(401),
            // A game started: the part waits for the next pass, and this try doesn't count.
            Err(Failure::Stopped) => Step::Later { request: req.id.clone(), name: entry.name.clone(), why: Failure::Stopped },
            Err(why) if (why.no_answer() || matches!(why, Failure::Broke | Failure::Server(_))) && tries + 1 < MAX_TRIES => Step::Later { request: req.id.clone(), name: entry.name.clone(), why },
            Err(why) => {
                drop_parts(&dir, &entry);
                ended(entry.name.clone(), Report::Failed, Some(reason_for(&why)), None)
            }
        }
    };
    Pass { advertised, step }
}

/// The moment as the App sees it: a pass starts only when all of it is quiet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// Paired by QR code: an account, its token and RomM's id of this Pocket.
    pub paired: bool,
    pub online: bool,
    /// A game runs or starts (its preparation, a start's own download).
    pub game: bool,
    /// An update of pocket-ui runs.
    pub update: bool,
    /// Kids Mode is on: nothing new lands on the shelf by itself.
    pub kids: bool,
    /// The games folders are read only here (the dArkOS port): nothing could land.
    pub read_only: bool,
}

/// What the App does after a pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct After {
    /// A line for the shelf.
    pub line: Option<String>,
    /// A game landed on the card: the shelf reads its folder again.
    pub landed: Option<Landed>,
    /// More requests wait: ask again in a moment rather than at the next tick.
    pub soon: bool,
}

/// The App's side between passes: whether to ask, the pass under way, what earlier passes left.
#[derive(Default)]
pub struct Asker {
    /// The server or pairing has no installs from its web page: no more questions until the next pairing or start.
    off: bool,
    advertised: bool,
    /// The pass under way: its download's progress, whose `stop` a game's start sets.
    under_way: Option<Arc<Progress>>,
    tries: HashMap<String, u32>,
    unreported: HashMap<String, Report>,
}

impl Asker {
    /// Whether a pass may start now.
    pub fn may_ask(&self, now: &Now) -> bool {
        !self.off && self.under_way.is_none() && now.paired && now.online && !now.game && !now.update && !now.kids && !now.read_only
    }

    /// A pass's job, when it may start now (`may_ask`); the progress is the one [`Asker::game_starts`] stops.
    pub fn begin(&mut self, now: &Now, server: &str, token: &str, device_id: &str, catalog: Option<Arc<Catalog>>) -> Option<(Job, Arc<Progress>)> {
        if !self.may_ask(now) {
            return None;
        }
        let progress = Arc::new(Progress::default());
        self.under_way = Some(progress.clone());
        let job = Job {
            server: server.to_string(),
            token: token.to_string(),
            device_id: device_id.to_string(),
            systems: Vec::new(),
            catalog,
            advertise: !self.advertised,
            tries: self.tries.clone(),
            unreported: self.unreported.clone(),
        };
        Some((job, progress))
    }

    /// A game starts: a download under way stops (its part stays, the request with RomM), and no pass starts until it ended.
    pub fn game_starts(&self) {
        if let Some(p) = &self.under_way {
            p.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }

    /// A pass is under way.
    pub fn busy(&self) -> bool {
        self.under_way.is_some()
    }

    /// A new pairing: RomM's record is checked again, and a server that had no installs is asked again.
    pub fn paired(&mut self) {
        *self = Asker { under_way: self.under_way.take(), ..Asker::default() };
    }

    /// A pass ended: what it means for the next one, and for the shelf.
    pub fn ended(&mut self, pass: Pass) -> After {
        self.under_way = None;
        self.advertised |= pass.advertised;
        match pass.step {
            Step::Off(status) => {
                println!("romm: no installs from RomM's page here ({status}); not asked again until the next pairing or start");
                self.off = true;
                After::default()
            }
            Step::Nothing => After::default(),
            Step::Wait(why) => {
                println!("romm: installs not asked for: {why:?}");
                After::default()
            }
            Step::Later { request, name, why } => {
                println!("romm: install of {name} broke off ({why:?}); its part waits for the next try");
                if why != Failure::Stopped {
                    *self.tries.entry(request).or_default() += 1;
                }
                After::default()
            }
            Step::Ended(e) => {
                println!("romm: install of {} ended: {}{}", e.name, e.report.code(), e.reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default());
                self.tries.remove(&e.request);
                if e.reported {
                    self.unreported.remove(&e.request);
                } else {
                    self.unreported.insert(e.request.clone(), e.report);
                }
                let line = match e.report {
                    Report::Done => Some(format!("Installed from RomM · {}", e.name)),
                    Report::Failed if !e.name.is_empty() => Some(format!("Couldn't install from RomM · {}", e.name)),
                    Report::Failed => Some("Couldn't install a game from RomM".to_string()),
                    Report::AlreadyInstalled => None,
                };
                After { line, landed: e.landed, soon: e.more }
            }
        }
    }
}

#[cfg(test)]
#[path = "romm_installs_tests.rs"]
mod tests;
