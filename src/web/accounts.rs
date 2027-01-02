//! Only a worker talks to the services. The App commits the verified change alongside other Settings edits.
//! Never serialize a credential type or return an upstream error (it could echo the request).

use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use serde::Deserialize;
use serde_json::json;

use super::api::Ctx;
use super::http::{Request, Response};
use super::Edit;
use crate::achievements::{account::Account, api, http as transport};
use crate::romm::{self, Failure};
use crate::romm_pairing::{Slot, Verified};
use crate::screenscraper::{self, Login, Refusal};

pub const SCREENSCRAPER_OFF: &str = "ScreenScraper is off.";
pub const GAME_RUNNING: &str = "A game is running. Try again after quitting.";

fn disabled() -> Response {
    Response::json(409, &json!({ "error": SCREENSCRAPER_OFF, "enabled": false }))
}

pub(super) struct Verifier {
    achievements: fn() -> Box<dyn transport::Transport>,
    available: fn() -> bool,
    verify: fn(&super::Shared, &Login, &(dyn Fn() -> bool + Sync)) -> screenscraper::LoginAnswer,
}

impl Verifier {
    pub(super) fn system() -> Self {
        Self {
            achievements: || transport::system(transport::user_agent(None)),
            available: screenscraper::available,
            verify: |shared, login, stop| screenscraper::verify_login(&shared.data_dir, login, stop),
        }
    }
}

pub(super) fn status(ctx: &Ctx) -> Response {
    let dir = &ctx.shared.data_dir;
    let account = Account::load(dir);
    let login = screenscraper::login(dir);
    Response::json(200, &json!({
        "romm": if ctx.romm_available { ctx.romm.lock().unwrap().public(dir) } else { json!({"available": false}) },
        "retroachievements": {
            "signed_in": account.is_some(),
            "username": account.as_ref().map_or("", |a| a.username.as_str()),
            "display_name": account.as_ref().map_or("", |a| a.display_name.as_str()),
            "hardcore": account.is_some_and(|a| a.hardcore),
        },
        "screenscraper": {
            "available": (ctx.accounts.available)(),
            "enabled": ctx.shared.screenscraper_permission().is_some(),
            "signed_in": login.is_some(),
            "username": login.as_ref().map_or("", |l| l.user.as_str()),
        }
    }))
}

/// The password used to obtain a RetroAchievements token never reaches the event loop.
#[derive(Clone, PartialEq)]
pub enum Change {
    Romm(RommEdit),
    RetroAchievements(Option<Account>),
    ScreenScraper(Option<(Login, (u32, u32), u64)>),
}

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Romm(_) => "RomM",
            Self::RetroAchievements(_) => "RetroAchievements",
            Self::ScreenScraper(_) => "ScreenScraper",
        })
    }
}

impl Change {
    /// Called only after claiming the edit. The live pages take the saved choices and quota.
    /// The handheld also retracts the copies passed to external emulators when signing out.
    pub fn save(self, data: &Path, remove_achievements: fn(&Path) -> bool) -> Result<Self, String> {
        let failed = || "Could not save the account change.".to_string();
        match self {
            Self::Romm(ref edit) => edit.save(data)?,
            Self::RetroAchievements(Some(account)) => {
                let saved = account.save_login(data).map_err(|_| failed())?;
                return Ok(Self::RetroAchievements(Some(saved)));
            }
            Self::RetroAchievements(None) if !remove_achievements(data) => return Err(failed()),
            Self::ScreenScraper(Some((ref login, _, _))) => screenscraper::save_login(data, login).map_err(|_| failed())?,
            Self::ScreenScraper(None) if !screenscraper::forget_login(data) => return Err(failed()),
            _ => {}
        }
        Ok(self)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    username: String,
    password: String,
}

fn credentials(req: &Request, body: &mut impl Read) -> Result<Login, Response> {
    let invalid = || Response::error(400, "Invalid sign-in request.");
    let len = req.content_length.unwrap_or(0);
    if len > 4096 {
        return Err(Response::error(413, "Invalid sign-in request."));
    }
    let mut bytes = zeroize::Zeroizing::new(vec![0; len as usize]);
    body.read_exact(&mut bytes).map_err(|_| invalid())?;
    let Credentials { username, password } = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let login = Login { user: username.trim().to_owned(), password };
    if login.user.is_empty() || login.password.is_empty() || username.contains(['\n', '\r', '\0']) || login.password.contains(['\n', '\r', '\0']) {
        return Err(Response::error(400, "Enter a username and password without line breaks."));
    }
    Ok(login)
}

pub(super) fn change(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let stopped = || ctx.stopped.load(Ordering::Relaxed) || ctx.shared.playing();
    let paused = || if ctx.shared.playing() {
        super::api::playing_response()
    } else {
        Response::error(503, "The companion is paused.")
    };
    let slot = || ctx.shared.account_check.try_lock().map_err(|_| Response::error(429, "Another sign-in is in progress."));
    let rejected = || Response::error(400, "Check your username and password.");
    let change = match req.path.as_str() {
        "/api/accounts/retroachievements/logout" => Change::RetroAchievements(None),
        "/api/accounts/screenscraper/logout" => Change::ScreenScraper(None),
        "/api/accounts/retroachievements" => {
            let _slot = slot()?;
            let login = credentials(req, body)?;
            let result = api::login(&*(ctx.accounts.achievements)(), &login.user, &login.password);
            drop(login);
            if stopped() {
                return Err(paused());
            }
            let account = result.map_err(|e| match e {
                api::LoginError::Credentials(_) => rejected(),
                _ => Response::error(503, "Could not reach RetroAchievements. Try again later."),
            })?;
            if account.username.is_empty() || account.token.is_empty() {
                return Err(rejected());
            }
            Change::RetroAchievements(Some(account))
        }
        "/api/accounts/screenscraper" => {
            if !(ctx.accounts.available)() {
                return Err(Response::error(400, "ScreenScraper is unavailable on this Pocket."));
            }
            let permission = ctx.shared.screenscraper_permission().ok_or_else(disabled)?;
            let revoked = || ctx.shared.screenscraper_permission() != Some(permission);
            let _slot = slot()?;
            let login = credentials(req, body)?;
            if revoked() {
                return Err(disabled());
            }
            let answer = (ctx.accounts.verify)(&ctx.shared, &login, &|| revoked() || stopped());
            if revoked() {
                return Err(disabled());
            }
            if stopped() {
                return Err(paused());
            }
            let (_, today) = answer.map_err(|why| match why {
                Some(Refusal::LoginRefused) => rejected(),
                _ => Response::error(503, why.unwrap_or(Refusal::Unreachable).message()),
            })?;
            Change::ScreenScraper(Some((login, today, permission)))
        }
        _ => return Err(Response::error(404, "Not found.")),
    };
    if stopped() {
        return Err(paused());
    }
    ctx.shared.edit(Edit::Account(Box::new(change))).map_err(|why| match why.as_str() {
        SCREENSCRAPER_OFF => disabled(),
        GAME_RUNNING => super::api::playing_response(),
        _ => Response::error(409, "Could not save the account change."),
    })?;
    Ok(status(ctx))
}

/// Only public data is kept between requests. A cancelled worker still owns its
/// slot until the outstanding network call returns.
#[derive(Default)]
pub(super) enum RommStatus {
    #[default]
    Idle,
    Starting(String),
    Approve { server: String, url: String, code: String },
    Saving,
    Cancelled,
    Failed(String, Failure),
}

impl RommStatus {
    fn public(&self, dir: &Path) -> serde_json::Value {
        let account = romm::account(dir);
        let mut state = json!({
            "available": true,
            "signed_in": account.is_some(),
            "username": account.as_ref().map_or("", |a| &a.user),
            "server": account.as_ref().map_or("", |a| &a.server),
            "pending": if account.is_some() { crate::romm_pairing::pending(dir) } else { 0 },
            "saves": account.as_ref().is_some_and(|a| a.saves),
        });
        match self {
            Self::Idle => {}
            Self::Starting(server) => state["pairing"] = json!({"server":server}),
            Self::Approve { server, url, code } => state["pairing"] = json!({"server":server,"url":url,"code":code}),
            Self::Saving => state["finishing"] = json!("saving"),
            Self::Cancelled => state["finishing"] = json!("cancelled"),
            Self::Failed(server, reason) => {
                state["attempt"] = json!(server);
                state["error"] = json!(match reason {
                    Failure::Denied => "denied",
                    Failure::Expired => "expired",
                    Failure::OldServer => "old",
                    Failure::BadCode => "code",
                    Failure::NotRomm => "address",
                    Failure::Unreachable => "unreachable",
                    Failure::NoAccess => "access",
                    Failure::UnknownOwner => "owner",
                    Failure::CantWrite => "save",
                    _ => "failed",
                });
            }
        }
        state
    }
}

#[derive(Clone)]
pub struct RommEdit {
    pub verified: Option<Verified>,
    state: Arc<Mutex<RommStatus>>,
    stopped: Arc<AtomicBool>,
    shared: Weak<super::Shared>,
    games: u64,
}

impl PartialEq for RommEdit {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state) && self.verified == other.verified
    }
}

impl RommEdit {
    pub fn new(ctx: &Ctx) -> Self {
        Self {
            verified: None,
            state: ctx.romm.clone(),
            stopped: ctx.stopped.clone(),
            shared: Arc::downgrade(&ctx.shared),
            games: ctx.shared.games_started.load(Ordering::Relaxed),
        }
    }

    fn interrupted(&self) -> bool {
        self.stopped.load(Ordering::Acquire) || self.shared.upgrade().is_none_or(|s| s.playing() || s.games_started.load(Ordering::Relaxed) != self.games)
    }

    fn save(&self, data: &Path) -> Result<(), String> {
        {
            let mut state = self.state.lock().unwrap();
            if self.interrupted() || matches!(*state, RommStatus::Cancelled) {
                return Err(GAME_RUNNING.into());
            }
            *state = RommStatus::Saving;
        }
        if let Some(verified) = &self.verified {
            verified.commit(data).map_err(|f| f.words())?;
        } else {
            romm::forget_login(data);
            if romm::token(data).is_some() {
                return Err(Failure::CantWrite.words());
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    server: String,
    code: Option<String>,
}

pub(super) fn romm_change(ctx: &Ctx, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    if !ctx.romm_available {
        return Err(Response::error(404, "Not found."));
    }
    let state = ctx.romm.clone();
    if req.path == "/api/accounts/romm/cancel" {
        let mut current = state.lock().unwrap();
        match *current {
            RommStatus::Starting(_) | RommStatus::Approve { .. } => *current = RommStatus::Cancelled,
            RommStatus::Failed(..) => *current = RommStatus::Idle,
            _ => {}
        }
        drop(current);
        return Ok(status(ctx));
    }
    let shared = ctx.shared.clone();
    let mut edit = RommEdit::new(ctx);
    let busy = || Response::error(429, "Another sign-in is in progress.");
    if req.path == "/api/accounts/romm/logout" {
        let slot = Slot::take(&shared.data_dir).ok_or_else(busy)?;
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Confirmation {
            confirm: bool,
            pending: usize,
        }
        let invalid = || Response::error(400, "Invalid pairing request.");
        let len = req.content_length.unwrap_or(0);
        if len > 4096 { return Err(invalid()); }
        let mut bytes = vec![0; len as usize];
        body.read_exact(&mut bytes).map_err(|_| invalid())?;
        let confirmation: Confirmation = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if !confirmation.confirm { return Err(invalid()); }
        if confirmation.pending != crate::romm_pairing::pending(&shared.data_dir) {
            return Ok(status(ctx));
        }
        let result = shared.edit(Edit::Account(Box::new(Change::Romm(edit))));
        *state.lock().unwrap() = RommStatus::Idle;
        result.map_err(|why| if why == GAME_RUNNING { super::api::playing_response() } else { Response::error(409, "Could not save the account change.") })?;
        let data = shared.data_dir.clone();
        std::thread::Builder::new().name("romm-forget".into()).spawn(move || {
            crate::romm_saves::forget(&data);
            crate::romm_states::forget(&data);
            drop(slot);
        }).map_err(|_| Response::error(409, "Could not save the account change."))?;
        return Ok(status(ctx));
    }
    let invalid = || Response::error(400, "Invalid pairing request.");
    let len = req.content_length.unwrap_or(0);
    if len > 4096 {
        return Err(Response::error(413, "Invalid pairing request."));
    }
    let mut bytes = zeroize::Zeroizing::new(vec![0; len as usize]);
    body.read_exact(&mut bytes).map_err(|_| invalid())?;
    let Start { server, code } = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if server.contains(['\\', '{', '}', '?', '#']) || code.as_ref().is_some_and(|c| c.len() != 8 || !c.bytes().all(|b| b.is_ascii_alphanumeric())) {
        return Err(invalid());
    }
    let server = romm::normalize_server(&server).map_err(|_| invalid())?;
    let slot = Slot::take(&shared.data_dir).ok_or_else(busy)?;
    if edit.interrupted() {
        return Err(super::api::playing_response());
    }
    *state.lock().unwrap() = RommStatus::Starting(server.clone());
    let transport = ctx.romm_net;
    std::thread::Builder::new().name("romm-web".into()).spawn(move || {
        let net = transport();
        let cancelled = || matches!(*state.lock().unwrap(), RommStatus::Cancelled);
        let result = slot.pair(&*net, &server, code.as_deref(), &|| edit.interrupted() || cancelled(), &|p| {
            let mut current = state.lock().unwrap();
            if matches!(*current, RommStatus::Starting(_)) {
                *current = RommStatus::Approve { server: server.clone(), url: p.url, code: p.user_code };
            }
        }).and_then(|verified| verified.install(&shared.data_dir, |verified| {
            edit.verified = Some(verified);
            shared.edit(Edit::Account(Box::new(Change::Romm(edit)))).map_err(|why| {
                if why == GAME_RUNNING { Failure::Stopped } else { Failure::CantWrite }
            })
        }));
        let mut current = state.lock().unwrap();
        *current = match result {
            Err(f) if f != Failure::Stopped && !matches!(*current, RommStatus::Cancelled) => RommStatus::Failed(server, f),
            _ => RommStatus::Idle,
        };
        drop(slot);
    }).map_err(|_| {
        *ctx.romm.lock().unwrap() = RommStatus::Idle;
        busy()
    })?;
    Ok(status(ctx))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::tests::{rig_ctx, walk, Answer, Rig};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    const STATUS: &str = "/api/accounts";
    const ACHIEVEMENTS: &str = "/api/accounts/retroachievements";
    const PICTURES: &str = "/api/accounts/screenscraper";
    const PASSWORD: &str = "canary-password";
    const TOKEN: &str = "canary-token";
    const GOOD: &[u8] = br#"{"username":"Player","password":"canary-password "}"#;
    const WRONG: &[u8] = br#"{"username":"Player","password":"wrong"}"#;
    const OFFLINE: &[u8] = br#"{"username":"Player","password":"offline"}"#;

    struct Offline;
    impl transport::Transport for Offline {
        fn call(&self, req: &transport::Request) -> transport::Response {
            let post = req.post_data.as_deref().unwrap();
            assert!(post.starts_with("r=login2&u=Player&p="));
            if post.ends_with("offline") {
                return transport::Response::unreachable();
            }
            if post.ends_with("wrong") {
                return transport::Response {
                    status: 401,
                    body: br#"{"Success":false,"Error":"canary-password canary-token","Code":"invalid_credentials"}"#.to_vec(),
                };
            }
            assert!(post.contains(PASSWORD));
            transport::Response::ok(br#"{"Success":true,"User":"Player","Token":"canary-token","Score":0,"Messages":0}"#.to_vec())
        }
    }

    fn server(available: bool) -> Rig {
        with_verifier(available, true, |_, login, _| match login.password.as_str() {
            "canary-password " if login.user == "Player" => Ok((Default::default(), (7, 100))),
            "offline" => Err(None),
            _ => Err(Some(Refusal::LoginRefused)),
        })
    }

    fn with_verifier(available: bool, enabled: bool, verify: fn(&crate::web::Shared, &Login, &(dyn Fn() -> bool + Sync)) -> screenscraper::LoginAnswer) -> Rig {
        rig_ctx("accounts", false, |ctx| {
            ctx.shared.set_screenscraper_enabled(enabled);
            ctx.accounts = Verifier {
                achievements: || Box::new(Offline),
                available: if available { || true } else { || false },
                verify,
            };
            let data = ctx.shared.data_dir.clone();
            *ctx.shared.edits.lock().unwrap() = Some(Box::new(move |edit, reply| {
                clean(&format!("{edit:?}"));
                let Edit::Account(change) = edit else { panic!("unexpected edit") };
                assert!(reply.claim());
                reply.send(change.save(&data, Account::remove).map(|_| ())).is_ok()
            }));
        })
    }

    fn clean(text: &str) {
        assert!(!text.contains(PASSWORD) && !text.contains(TOKEN) && !text.contains(PRIVATE) && !text.contains(ACCESS) && !text.contains("device_code"), "credential disclosure");
    }

    fn check(a: Answer, expected: u16) -> serde_json::Value {
        clean(&a.head);
        clean(&String::from_utf8_lossy(&a.body));
        assert_eq!(a.header("cache-control").as_deref(), Some("no-store"));
        assert_eq!(a.status, expected);
        a.json()
    }

    #[test]
    fn screenscraper_off_never_contacts_the_service_or_writes_but_allows_logout() {
        use std::sync::atomic::AtomicUsize;
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        let r = with_verifier(true, false, |_, _, _| {
            CALLS.fetch_add(1, Ordering::SeqCst);
            Ok((Default::default(), (1, 100)))
        });
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let dir = &r.shared.data_dir;
        let files = || walk(dir).into_iter().map(|path| {
            let bytes = fs::read(&path).unwrap();
            (path, bytes)
        }).collect::<std::collections::BTreeMap<_, _>>();
        let before = files();
        let response = r.req("POST", PICTURES, &headers, GOOD);
        assert_eq!((CALLS.load(Ordering::SeqCst), files() == before, response.status), (0, true, 409));
        assert_eq!(check(response, 409), json!({"error":"ScreenScraper is off.","enabled":false}));
        screenscraper::save_login(dir, &Login { user: "Previous".into(), password: PASSWORD.into() }).unwrap();
        let state = check(r.req("GET", STATUS, &headers, b""), 200);
        assert_eq!(state["screenscraper"], json!({"available":true,"enabled":false,"signed_in":true,"username":"Previous"}));
        let out = check(r.req("POST", &format!("{PICTURES}/logout"), &headers, b""), 200);
        assert_eq!(out["screenscraper"]["signed_in"], false);
        assert!(!dir.join("screenscraper/login").exists());
        assert_eq!(CALLS.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn screenscraper_revokes_an_inflight_check_on_toggle_or_game_start() {
        let r = with_verifier(true, true, |shared, login, stop| {
            assert!(!stop());
            if login.user == "Player" {
                shared.set_screenscraper_enabled(false);
                assert!(stop());
                shared.set_screenscraper_enabled(true);
            } else {
                shared.game_running.store(true, Ordering::SeqCst);
            }
            assert!(stop());
            Ok((Default::default(), (7, 100)))
        });
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let post = |body: &[u8], code| check(r.req("POST", PICTURES, &headers, body), code);
        post(GOOD, 409);
        assert!(!r.shared.data_dir.join("screenscraper/login").exists());
        assert_eq!(post(br#"{"username":"Game","password":"example"}"#, 503)["playing"], true);
        assert!(!r.shared.data_dir.join("screenscraper/login").exists());
    }

    #[test]
    fn one_slow_sign_in_leaves_other_workers_free_for_status_and_logout() {
        let r = server(true);
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let _busy = r.shared.account_check.lock().unwrap();
        for service in [PICTURES, ACHIEVEMENTS] {
            check(r.req("POST", service, &headers, GOOD), 429);
            check(r.req("POST", &format!("{service}/logout"), &headers, b""), 200);
        }
        check(r.req("GET", STATUS, &headers, b""), 200);
    }

    #[test]
    fn screenscraper_reports_the_reason_for_each_refusal() {
        use Refusal::*;
        const REASONS: [Refusal; 9] = [DayDone, QuotaToday, Closed, Outdated, DevRefused, Busy, UnknownToday, PicturesRefused, Unreachable];
        let r = with_verifier(true, true, |_, login, _| Err(Some(REASONS[login.user.parse::<usize>().unwrap()])));
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let replies: Vec<_> = (0..REASONS.len()).map(|i| {
            let body = json!({"username":i.to_string(), "password":PASSWORD}).to_string();
            check(r.req("POST", PICTURES, &headers, body.as_bytes()), 503)["error"].clone()
        }).collect();
        assert_eq!(replies, REASONS.map(Refusal::message));
        assert!(!r.shared.data_dir.join("screenscraper/login").exists());
    }

    #[test]
    fn accounts_require_a_session_origin_and_csrf_and_pause_for_games() {
        let r = server(true);
        let (cookie, csrf) = r.pair();
        let auth = ("Cookie", cookie.as_str());
        let token = ("X-CSRF-Token", csrf.as_str());
        let foreign = ("Origin", "http://other.invalid");
        check(r.req("GET", STATUS, &[], b""), 401);
        check(r.req("GET", STATUS, &[auth, foreign], b""), 403);
        for service in [ACHIEVEMENTS, PICTURES] {
            for path in [service.to_string(), format!("{service}/logout")] {
                let post = |headers: &[(&str, &str)]| r.req("POST", &path, headers, GOOD);
                check(post(&[]), 401);
                check(post(&[auth]), 403);
                check(post(&[auth, ("X-CSRF-Token", "wrong")]), 403);
                check(post(&[auth, token, foreign]), 403);
                check(post(&[auth, token, ("Sec-Fetch-Site", "cross-site")]), 403);
                r.shared.game_running.store(true, Ordering::Relaxed);
                assert_eq!(check(post(&[auth, token]), 503)["playing"], true);
                r.shared.game_running.store(false, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn accounts_refuse_invalid_bodies_and_unavailable_service() {
        let r = server(false);
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        assert_eq!(check(r.req("GET", STATUS, &headers, b""), 200)["screenscraper"]["available"], false);
        check(r.req("POST", PICTURES, &headers, GOOD), 400);
        assert!(screenscraper::login(&r.shared.data_dir).is_none());
        let r = server(true);
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        for path in [ACHIEVEMENTS, PICTURES] {
            check(r.req("POST", path, &headers, &[b'x'; 4097]), 413);
            for body in ["{", "{}", r#"{"username":" ","password":"p"}"#, r#"{"username":"x","password":""}"#,
                r#"{"username":"a\rb","password":"p"}"#, r#"{"username":"a","password":"canary-password\n"}"#] {
                check(r.req("POST", path, &headers, body.as_bytes()), 400);
            }
        }
    }

    #[test]
    fn accounts_round_trip_private_files_and_keep_the_previous_login_on_failure() {
        let r = server(true);
        let dir = &r.shared.data_dir;
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let get = || check(r.req("GET", STATUS, &headers, b""), 200);
        let post = |path: &str, body: &[u8], code| check(r.req("POST", path, &headers, body), code);
        let empty = get();
        assert_eq!(empty, json!({
            "romm":{"available":true,"signed_in":false,"server":"","username":"","saves":false,"pending":0},
            "retroachievements":{"signed_in":false,"username":"","display_name":"","hardcore":false},
            "screenscraper":{"available":true,"enabled":true,"signed_in":false,"username":""}
        }));
        Account { username: "player".into(), token: "old".into(), hardcore: true, ..Default::default() }.save(dir).unwrap();
        let signed_in = post(ACHIEVEMENTS, GOOD, 200);
        assert_eq!(signed_in["retroachievements"], json!({"signed_in":true,"username":"Player","display_name":"","hardcore":true}));
        assert_eq!(get(), signed_in);
        assert!(Account::load(dir).unwrap().token == TOKEN);
        for path in walk(dir) {
            assert!(!String::from_utf8_lossy(&fs::read(path).unwrap()).contains(PASSWORD));
        }
        let both = post(PICTURES, GOOD, 200);
        assert_eq!(both["screenscraper"], json!({"available":true,"enabled":true,"signed_in":true,"username":"Player"}));
        assert!(screenscraper::login(dir).unwrap().password == "canary-password ");
        for (service, file) in [(ACHIEVEMENTS, Account::path(dir)), (PICTURES, dir.join("screenscraper/login"))] {
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
            let before = fs::read(&file).unwrap();
            assert!(post(service, WRONG, 400)["error"].as_str().unwrap().contains("password"));
            post(service, OFFLINE, 503);
            assert!(before == fs::read(&file).unwrap());
            assert_eq!(get(), both);
        }
        let log = dir.join("logs/pocket-ui.log");
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(log, format!("library: {PASSWORD}\nweb: {TOKEN}\n")).unwrap();
        let zip = r.req("GET", "/api/diagnostics", &headers, b"");
        assert_eq!(zip.status, 200);
        let files = crate::report::unzip(&zip.body);
        assert_eq!(files.len(), 2);
        for (_, bytes) in files {
            clean(&String::from_utf8_lossy(&bytes));
        }
        assert_eq!(post(&format!("{PICTURES}/logout"), b"", 200), signed_in);
        assert!(!dir.join("screenscraper/login").exists());
        assert_eq!(post(&format!("{ACHIEVEMENTS}/logout"), b"", 200), empty);
        assert!(!Account::path(dir).exists());
        assert_eq!(get(), empty);
    }

    const ROMM: &str = "/api/accounts/romm";
    const CANCEL: &str = "/api/accounts/romm/cancel";
    const LOGOUT: &str = "/api/accounts/romm/logout";
    const PRIVATE: &str = "private-device-canary";
    const ACCESS: &str = "private-access-canary";
    const START: &[u8] = br#"{"server":"https://Games.test/library/"}"#;

    struct FakeRomm;

    impl romm::Net for FakeRomm {
        fn call(&self, _: &str, url: &str, token: Option<&str>, body: Option<&str>) -> romm::Answer {
            let (status, json) = if url.ends_with("/device/init") {
                if url.contains("old.test") {
                    (404, json!({}))
                } else {
                    (200, json!({"device_code":PRIVATE,"user_code":"AB12CD34","interval":2,
                        "verification_path_complete":format!("//other.invalid/?private={PRIVATE}")}))
                }
            } else if url.ends_with("/device/token") {
                assert!(body.unwrap().contains(PRIVATE));
                if url.contains("denied.test") {
                    (400, json!({"detail":"access_denied","message":PRIVATE}))
                } else if url.contains("expired.test") {
                    (400, json!({"detail":"expired_token","message":ACCESS}))
                } else {
                    (200, json!({"access_token":ACCESS,"device_id":"test-device"}))
                }
            } else if url.ends_with("/heartbeat") {
                (200, json!({"SYSTEM":{"VERSION":"4.9"}}))
            } else if url.ends_with("/client-tokens/exchange") {
                assert!(body.unwrap().contains("12345678"));
                (200, json!({"raw_token":ACCESS}))
            } else {
                assert!(url.ends_with("/users/me") && token == Some(ACCESS));
                (200, json!({"username":"River"}))
            };
            romm::Answer { status, body: json.to_string().into_bytes() }
        }

        fn fetch(&self, _: &str, _: &str, _: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> romm::Fetched {
            panic!("unexpected download")
        }
    }

    fn romm_server() -> Rig {
        rig_ctx("romm-web", false, |ctx| {
            ctx.romm_net = || Box::new(FakeRomm);
            let dir = ctx.shared.data_dir.clone();
            *ctx.shared.edits.lock().unwrap() = Some(Box::new(move |edit, reply| {
                clean(&format!("{edit:?}"));
                let Edit::Account(change) = edit else { panic!("unexpected edit") };
                assert!(reply.claim());
                reply.send(change.save(&dir, Account::remove).map(|_| ())).is_ok()
            }));
        })
    }

    fn until(r: &Rig, headers: &[(&str, &str)], ready: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + crate::testutil::timeout(Duration::from_secs(8));
        loop {
            let state = check(r.req("GET", STATUS, headers, b""), 200)["romm"].clone();
            if ready(&state) {
                return state;
            }
            assert!(Instant::now() < deadline, "pairing did not reach the expected state");
            std::thread::sleep(Duration::from_millis(80));
        }
    }

    #[test]
    fn romm_approval_keeps_credentials_out_of_responses_and_logs() {
        const CHILD: &str = "POCKET_TEST_ROMM_APPROVAL";
        if std::env::var_os(CHILD).is_none() {
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["web::accounts::tests::romm_approval_keeps_credentials_out_of_responses_and_logs", "--exact", "--nocapture"])
                .env(CHILD, "1").output().unwrap();
            let log = String::from_utf8_lossy(&out.stdout);
            clean(&log);
            clean(&String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success() && log.contains("1 passed") && log.contains("POST /api/accounts"), "approval or credential disclosure check failed");
            return;
        }
        let r = romm_server();
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let post = |path, body: &[u8], expected| check(r.req("POST", path, &headers, body), expected);
        let slot = Slot::take(&r.shared.data_dir).unwrap();
        post(ROMM, START, 429);
        drop(slot);
        post(ROMM, START, 200);
        let state = until(&r, &headers, |v| v["pairing"]["code"].is_string());
        assert_eq!(state["pairing"], json!({"server":"https://games.test/library","code":"AB12CD34",
            "url":"https://games.test/library/pair/device?user_code=AB12CD34"}));
        assert!(Slot::take(&r.shared.data_dir).is_none());
        post(ROMM, START, 429);
        post(LOGOUT, b"", 429);
        let state = until(&r, &headers, |v| v["signed_in"] == true && v["finishing"].is_null());
        assert_eq!(state["username"], "River");
        assert_eq!(state["saves"], true);
        assert!(romm::token(&r.shared.data_dir).as_deref() == Some(ACCESS));
        assert_eq!(post(LOGOUT, br#"{"confirm":true,"pending":0}"#, 200)["romm"]["signed_in"], false);
        assert!(romm::token(&r.shared.data_dir).is_none());
    }

    #[test]
    fn romm_logout_requires_confirmation_and_returns_while_sync_is_busy() {
        use crate::romm_saves::{Base, Book};
        let r = romm_server();
        let data = &r.shared.data_dir;
        romm::save_account(data, &romm::Account { server: "https://games.test".into(), ..Default::default() }, ACCESS).unwrap();
        let mut book = Book::default();
        book.games.insert(17, Base { waiting: true, ..Default::default() });
        book.save(data).unwrap();
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let post = |body: &[u8], code| check(r.req("POST", LOGOUT, &headers, body), code);
        post(b"", 400);
        post(br#"{"confirm":false,"pending":1}"#, 400);
        let stale = post(br#"{"confirm":true,"pending":0}"#, 200);
        assert_eq!(stale["romm"]["pending"], 1);
        assert!(romm::account(data).is_some());
        let (ready, held) = std::sync::mpsc::channel();
        let (release, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let _lock = crate::romm_saves::ONE.lock().unwrap_or_else(|e| e.into_inner());
            ready.send(()).unwrap();
            wait.recv_timeout(std::time::Duration::from_secs(3)).is_ok()
        });
        held.recv().unwrap();
        assert_eq!(post(br#"{"confirm":true,"pending":1}"#, 200)["romm"]["signed_in"], false);
        assert!(Book::path(data).exists() && Slot::take(data).is_none());
        release.send(()).unwrap();
        assert!(worker.join().unwrap());
        until(&r, &headers, |_| Slot::take(data).is_some());
        assert!(!Book::path(data).exists());
    }

    #[test]
    fn romm_retries_a_transient_profile_error_and_recovers_the_old_user() {
        struct Profiles(AtomicBool);
        impl romm::Net for Profiles {
            fn call(&self, method: &str, url: &str, token: Option<&str>, body: Option<&str>) -> romm::Answer {
                if url.ends_with("/users/me") {
                    if token == Some(ACCESS) && !self.0.swap(true, Ordering::SeqCst) {
                        return romm::Answer { status: 503, body: vec![] };
                    }
                    assert!(matches!(token, Some(ACCESS | "prior")));
                    return romm::Answer { status: 200, body: br#"{"username":"River"}"#.to_vec() };
                }
                FakeRomm.call(method, url, token, body)
            }
            fn fetch(&self, _: &str, _: &str, _: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> romm::Fetched {
                panic!("unexpected download")
            }
        }
        let data = crate::testutil::TestDir::new("romm-profile");
        let server = "http://old.test";
        romm::save_account(&data, &romm::Account { server: server.into(), ..Default::default() }, "prior").unwrap();
        crate::romm_saves::update_book(&data, |b| b.games.entry(42).or_default().waiting = true);
        let slot = Slot::take(&data).unwrap();
        let verified = slot.pair(&Profiles(AtomicBool::new(false)), server, Some("12345678"), &|| false, &|_| unreachable!()).unwrap();
        assert!(verified.save(&data).unwrap().same_account());
        assert_eq!(romm::account(&data).unwrap().user, "River");
        assert_eq!(crate::romm_saves::Book::load(&data).waiting(), [42]);
    }

    #[test]
    fn romm_decline_expiry_cancel_game_and_legacy_code() {
        let r = romm_server();
        let (cookie, csrf) = r.pair();
        let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
        let post = |path, body: &[u8]| check(r.req("POST", path, &headers, body), 200);
        for reason in ["denied", "expired", "cancel", "game", "old"] {
            post(ROMM, format!(r#"{{"server":"http://{reason}.test"}}"#).as_bytes());
            if matches!(reason, "cancel" | "game") {
                until(&r, &headers, |v| v["pairing"]["code"].is_string());
                if reason == "cancel" {
                    post(CANCEL, b"");
                } else {
                    r.shared.games_started.fetch_add(1, Ordering::Relaxed);
                }
            }
            let state = until(&r, &headers, |v| v["pairing"].is_null() && v["finishing"].is_null());
            assert_eq!(state["signed_in"], false);
            if matches!(reason, "cancel" | "game") {
                assert!(state["error"].is_null());
            } else {
                assert_eq!(state["error"], reason);
            }
            assert!(romm::account(&r.shared.data_dir).is_none());
        }
        post(ROMM, br#"{"server":"http://old.test","code":"12345678"}"#);
        let state = until(&r, &headers, |v| v["signed_in"] == true && v["finishing"].is_null());
        assert_eq!(state["saves"], false);
    }

    #[test]
    fn romm_cancel_or_game_before_claim_rejects_an_approved_edit() {
        for cancel in [true, false] {
            let (send, receive) = std::sync::mpsc::channel();
            let r = rig_ctx("romm-claim", false, |ctx| {
                ctx.romm_net = || Box::new(FakeRomm);
                *ctx.shared.edits.lock().unwrap() = Some(Box::new(move |edit, reply| send.send((edit, reply)).is_ok()));
            });
            let (cookie, csrf) = r.pair();
            let headers = [("Cookie", cookie.as_str()), ("X-CSRF-Token", csrf.as_str())];
            check(r.req("POST", ROMM, &headers, br#"{"server":"http://old.test","code":"12345678"}"#), 200);
            let (edit, reply) = receive.recv_timeout(crate::testutil::timeout(std::time::Duration::from_secs(3))).unwrap();
            let Edit::Account(change) = edit else { panic!("unexpected edit") };
            if cancel {
                check(r.req("POST", CANCEL, &headers, b""), 200);
            } else {
                r.shared.games_started.fetch_add(1, Ordering::Relaxed);
            }
            assert!(reply.claim());
            let result = change.save(&r.shared.data_dir, Account::remove);
            assert!(result.is_err());
            reply.send(result.map(|_| ())).unwrap();
            until(&r, &headers, |v| v["pairing"].is_null() && v["finishing"].is_null());
            assert!(romm::token(&r.shared.data_dir).is_none());
        }
    }

    #[test]
    fn romm_guards_every_mutation_and_has_no_password_login() {
        for available in [true, false] {
            let r = rig_ctx("romm-guards", false, |ctx| ctx.romm_available = available);
            let (cookie, csrf) = r.pair();
            let auth = ("Cookie", cookie.as_str());
            let token = ("X-CSRF-Token", csrf.as_str());
            assert_eq!(check(r.req("GET", STATUS, &[auth], b""), 200)["romm"]["available"], available);
            for path in [ROMM, CANCEL, LOGOUT] {
                let post = |headers: &[(&str, &str)]| r.req("POST", path, headers, START);
                check(post(&[]), 401);
                check(post(&[auth]), 403);
                check(post(&[auth, token, ("Origin", "https://other.invalid")]), 403);
                r.shared.game_running.store(true, Ordering::Relaxed);
                assert_eq!(check(post(&[auth, token]), 503)["playing"], true);
                r.shared.game_running.store(false, Ordering::Relaxed);
                if !available {
                    check(post(&[auth, token]), 404);
                }
            }
            if available {
                for invalid in [r#"{"server":"file:///etc"}"#, r#"{"server":"https://user@host"}"#, r#"{"server":"https://host","password":"no"}"#] {
                    check(r.req("POST", ROMM, &[auth, token], invalid.as_bytes()), 400);
                }
            }
        }
    }
}
