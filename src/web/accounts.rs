//! Only a worker talks to the services. The App commits the verified change alongside other Settings edits.
//! Never serialize a credential type or return an upstream error (it could echo the request).

use std::io::Read;
use std::path::Path;
use std::sync::atomic::Ordering;

use serde::Deserialize;
use serde_json::json;

use super::api::Ctx;
use super::http::{Request, Response};
use super::Edit;
use crate::achievements::{account::Account, api, http as transport};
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
    RetroAchievements(Option<Account>),
    ScreenScraper(Option<(Login, (u32, u32), u64)>),
}

impl std::fmt::Debug for Change {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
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
        assert!(!text.contains(PASSWORD) && !text.contains(TOKEN), "credential disclosure");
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
}
