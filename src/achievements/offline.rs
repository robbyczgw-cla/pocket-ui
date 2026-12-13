//! Achievements without network. A handheld is often offline when a game starts, and rc_client on its own would give
//! up then (no login, no game data). So the answers of the last online session are kept per game and stand in for the
//! server when it can't be reached:
//!
//! - `<data>/achievements/offline/<hash>.json`: the game's achievement set (`r=achievementsets`) and the player's unlocks
//!   (`r=startsession`), refreshed whenever the server answers, and an unlock confirmed by the server is added to it.
//! - `<data>/achievements/pending.json`: unlocks the server hasn't confirmed yet. Written as soon as an unlock is sent,
//!   removed when the server answers; the next session that gets online sends what is left (`api::award`, with the time
//!   it happened). Until then they count as unlocked, so the same achievement doesn't pop up twice.
//!
//! A token login that can't reach the server is answered from the account itself, so rc_client goes on to the game.
//! Nothing here invents an unlock or a server answer for anything else.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::account::Account;
use super::http::{Request, Response, Transport};

/// `key=value` of a request's POST body (URL-decoded enough for the keys used here: letters, digits, hashes).
pub fn param<'a>(post: &'a str, key: &str) -> Option<&'a str> {
    post.split('&').find_map(|kv| kv.strip_prefix(key).and_then(|rest| rest.strip_prefix('=')))
}

/// An unlock waiting for the server.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Unlock {
    pub id: u32,
    /// The game's hash, which the server wants with it.
    pub hash: String,
    /// Unix seconds when it happened.
    pub when: u64,
    /// Earned in Hardcore: it is sent as a hardcore unlock (an older file has none, softcore).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hardcore: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct Pending {
    pub username: String,
    pub unlocks: Vec<Unlock>,
}

impl Pending {
    /// The one file every account shared before each had a folder of its own; read for its own account only, and
    /// removed once that account's file took its unlocks over.
    pub fn path(data_dir: &Path) -> PathBuf {
        super::dir(data_dir).join("pending.json")
    }

    /// `<data>/achievements/users/<account>/pending.json`: an account's unlocks wait apart from every other account's.
    pub fn path_for(data_dir: &Path, username: &str) -> PathBuf {
        super::user_dir(data_dir, Some(username)).join("pending.json")
    }

    fn read(path: &Path) -> Option<Pending> {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok())
    }

    /// The waiting unlocks of the account `username` (its user name, not the name shown). Another account's stay in its
    /// own file, untouched, for when it signs in again.
    pub fn load(data_dir: &Path, username: &str) -> Pending {
        let own = Self::read(&Self::path_for(data_dir, username)).filter(|p| p.username.eq_ignore_ascii_case(username));
        let mut p = own.unwrap_or_else(|| Pending { username: username.to_string(), unlocks: Vec::new() });
        if let Some(old) = Self::read(&Self::path(data_dir)).filter(|o| o.username.eq_ignore_ascii_case(username)) {
            for u in old.unlocks {
                p.add(u.id, &u.hash, u.when, u.hardcore);
            }
        }
        p
    }

    /// Kept in the account's own file; the shared file of before goes once its unlocks for this account are kept here.
    pub fn save(&self, data_dir: &Path) {
        let path = Self::path_for(data_dir, &self.username);
        let done = if self.unlocks.is_empty() {
            match std::fs::remove_file(&path) {
                Ok(()) => true,
                Err(e) => e.kind() == std::io::ErrorKind::NotFound,
            }
        } else {
            match serde_json::to_vec(self).map_err(std::io::Error::other).and_then(|bytes| crate::fsutil::write_atomic(&path, &bytes)) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("achievements: can't keep the unlocks to send: {e}");
                    false
                }
            }
        };
        let legacy = Self::path(data_dir);
        if done && Self::read(&legacy).is_some_and(|o| o.username.eq_ignore_ascii_case(&self.username)) {
            let _ = std::fs::remove_file(&legacy);
        }
    }

    pub fn add(&mut self, id: u32, hash: &str, when: u64, hardcore: bool) {
        if let Some(u) = self.unlocks.iter_mut().find(|u| u.id == id && u.hash == hash) {
            // The same unlock again, now in Hardcore (it was softcore before): it goes as the better one.
            u.hardcore |= hardcore;
        } else {
            self.unlocks.push(Unlock {
                id,
                hash: hash.to_string(),
                when,
                hardcore,
            });
        }
    }

    pub fn remove(&mut self, id: u32) -> bool {
        let before = self.unlocks.len();
        self.unlocks.retain(|u| u.id != id);
        before != self.unlocks.len()
    }

    pub fn ids_for(&self, hash: &str) -> Vec<u32> {
        self.unlocks.iter().filter(|u| u.hash.eq_ignore_ascii_case(hash)).map(|u| u.id).collect()
    }

    /// Those of [`Pending::ids_for`] earned in Hardcore.
    pub fn hardcore_ids_for(&self, hash: &str) -> Vec<u32> {
        self.unlocks.iter().filter(|u| u.hardcore && u.hash.eq_ignore_ascii_case(hash)).map(|u| u.id).collect()
    }
}

/// What was kept of a game for playing it offline.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
struct Kept {
    #[serde(default)]
    sets: Option<Value>,
    #[serde(default)]
    session: Option<Value>,
}

fn kept_path(data_dir: &Path, hash: &str) -> PathBuf {
    let safe: String = hash.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    super::dir(data_dir).join("offline").join(format!("{}.json", safe.to_ascii_lowercase()))
}

fn load_kept(data_dir: &Path, hash: &str) -> Kept {
    std::fs::read(kept_path(data_dir, hash))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_kept(data_dir: &Path, hash: &str, kept: &Kept) {
    write_kept(&kept_path(data_dir, hash), kept);
}

fn write_kept(path: &Path, kept: &Kept) {
    if let Ok(bytes) = serde_json::to_vec(kept) {
        if let Err(e) = crate::fsutil::write_atomic(path, &bytes) {
            eprintln!("achievements: can't keep the game for offline play: {e}");
        }
    }
}

/// The game's achievements are the same for everyone and stay in `offline/<hash>.json`; the unlocks of a session are
/// the account's own: `users/<account>/offline/<hash>.json`.
fn session_path(data_dir: &Path, username: &str, hash: &str) -> PathBuf {
    let safe: String = hash.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    super::user_dir(data_dir, Some(username)).join("offline").join(format!("{}.json", safe.to_ascii_lowercase()))
}

/// `username`'s last session answer for the game: its own file, else the one kept before accounts had folders when
/// that went to this account ([`super::owns_legacy`]).
fn load_session(data_dir: &Path, username: &str, hash: &str) -> Option<Value> {
    let own: Option<Kept> = std::fs::read(session_path(data_dir, username, hash)).ok().and_then(|b| serde_json::from_slice(&b).ok());
    own.and_then(|k| k.session)
        .or_else(|| super::owns_legacy(data_dir, username).then(|| load_kept(data_dir, hash).session).flatten())
}

fn save_session(data_dir: &Path, username: &str, hash: &str, session: Value) {
    write_kept(&session_path(data_dir, username, hash), &Kept { sets: None, session: Some(session) });
}

/// Builds a [`super::snapshot::GameSet`] from the raw `achievementsets` + `startsession` JSON kept from the last online
/// play session (`<data>/achievements/offline/<hash>.json`), merging any pending offline unlocks. The unlocks are those
/// of `pending`'s account only (its own session file); without an account the list has none.
pub fn load_game_set_from_offline(data_dir: &Path, hash: &str, pending: Option<&Pending>) -> Option<super::snapshot::GameSet> {
    if hash.is_empty() {
        return None;
    }
    let kept = load_kept(data_dir, hash);
    let sets_val = kept.sets?;
    let body = serde_json::to_vec(&sets_val).ok()?;
    let parsed = super::api::parse_game_sets_response(&Response { status: 200, body }).ok()?;
    let mut soft: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut hard: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let session = pending.filter(|p| !p.username.is_empty()).and_then(|p| load_session(data_dir, &p.username, hash));
    if let Some(session) = session.as_ref() {
        for (key, target) in [("Unlocks", &mut soft), ("HardcoreUnlocks", &mut hard)] {
            if let Some(arr) = session.get(key).and_then(Value::as_array) {
                for u in arr {
                    if let Some(id) = u.get("ID").and_then(Value::as_u64) {
                        target.insert(id as u32);
                    }
                }
            }
        }
    }
    let mut set = super::snapshot::GameSet {
        game_id: parsed.game_id,
        title: parsed.title,
        hash: hash.to_string(),
        updated: 0,
        achievements: parsed
            .achievements
            .into_iter()
            .map(|a| {
                let hc = hard.contains(&a.id);
                let sc = hc || soft.contains(&a.id);
                super::snapshot::Trophy {
                    id: a.id,
                    title: a.title,
                    description: a.description,
                    points: a.points,
                    unlocked: sc,
                    hardcore: hc,
                    badge: a.badge,
                    kind: a.kind,
                }
            })
            .collect(),
    };
    if let Some(p) = pending {
        set.apply_pending(p);
    }
    Some(set)
}

/// The server's JSON when it says Success.
fn success(resp: &Response) -> Option<Value> {
    if resp.status != 200 {
        return None;
    }
    let v: Value = serde_json::from_slice(&resp.body).ok()?;
    (v.get("Success") == Some(&Value::Bool(true))).then_some(v)
}

/// Adds `ids` to a startsession answer's softcore unlocks, and `hardcore` (a part of them) to its hardcore ones too: a
/// hardcore unlock counts in both, as the server answers it. rc_client in Hardcore goes by the hardcore list only.
fn with_unlocks(mut session: Value, ids: &[u32], hardcore: &[u32], now: u64) -> Value {
    if let Some(obj) = session.as_object_mut() {
        for (key, ids) in [("Unlocks", ids), ("HardcoreUnlocks", hardcore)] {
            if ids.is_empty() {
                continue;
            }
            let list = obj.entry(key).or_insert_with(|| json!([]));
            if let Some(arr) = list.as_array_mut() {
                for id in ids {
                    if !arr.iter().any(|u| u.get("ID").and_then(Value::as_u64) == Some(*id as u64)) {
                        arr.push(json!({"ID": id, "When": now}));
                    }
                }
            }
        }
    }
    session
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// One request of rc_client: asks the server, keeps what is worth keeping, and stands in for it when it can't be
/// reached. `pending` are the unlocks of this account that wait for the server.
pub fn exchange(transport: &dyn Transport, data_dir: &Path, account: &Account, pending: &Pending, req: &Request) -> Response {
    let post = req.post_data.as_deref().unwrap_or_default();
    let resp = transport.call(req);
    let hash = param(post, "m").unwrap_or_default();
    match param(post, "r").unwrap_or_default() {
        // A token login without an answer: the account as it was last confirmed.
        "login2" if resp.failed() && param(post, "t").is_some() => {
            let name = if account.display_name.is_empty() {
                &account.username
            } else {
                &account.display_name
            };
            let body =
                json!({"Success": true, "User": account.username, "DisplayName": name, "Token": account.token, "Score": 0, "SoftcoreScore": 0, "Messages": 0});
            eprintln!("achievements: offline, signed in from the saved account");
            Response::ok(body.to_string())
        }
        "achievementsets" if !hash.is_empty() => {
            if let Some(v) = success(&resp) {
                let mut kept = load_kept(data_dir, hash);
                kept.sets = Some(v);
                save_kept(data_dir, hash, &kept);
                resp
            } else if resp.failed() {
                match load_kept(data_dir, hash).sets {
                    Some(v) => {
                        eprintln!("achievements: offline, using the achievements kept from the last time");
                        Response::ok(v.to_string())
                    }
                    None => resp,
                }
            } else {
                resp
            }
        }
        // The session's unlocks are the account's own: kept and answered from its own file only.
        "startsession" if !hash.is_empty() => {
            let (waiting, hard) = (pending.ids_for(hash), pending.hardcore_ids_for(hash));
            if let Some(v) = success(&resp) {
                save_session(data_dir, &account.username, hash, v.clone());
                // Unlocks still on their way count as unlocked already.
                Response::ok(with_unlocks(v, &waiting, &hard, now()).to_string())
            } else if resp.failed() {
                match load_session(data_dir, &account.username, hash) {
                    Some(v) => Response::ok(with_unlocks(v, &waiting, &hard, now()).to_string()),
                    None => resp,
                }
            } else {
                resp
            }
        }
        // Confirmed: the account's kept copy learns it, so an offline start next time knows.
        "awardachievement" if !hash.is_empty() => {
            if let (Some(_), Some(id)) = (success(&resp), param(post, "a").and_then(|a| a.parse::<u32>().ok())) {
                if let Some(s) = load_session(data_dir, &account.username, hash) {
                    let hard: &[u32] = if param(post, "h") == Some("1") { &[id] } else { &[] };
                    save_session(data_dir, &account.username, hash, with_unlocks(s, &[id], hard, now()));
                }
            }
            resp
        }
        _ => resp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::achievements::api::tests::Mock;
    use crate::testutil::TestDir;

    fn scratch(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("ra-offline-{name}"))
    }

    fn account() -> Account {
        Account {
            username: "Alex".into(),
            token: "Tk".into(),
            display_name: String::new(),
            hardcore: false,
        }
    }

    fn req(post: &str) -> Request {
        Request {
            url: "https://retroachievements.org/dorequest.php".into(),
            post_data: Some(post.into()),
            content_type: None,
        }
    }

    const SETS: &str = r#"{"Success":true,"GameId":1234,"Title":"Sample Game","Sets":[]}"#;
    const SESSION: &str = r#"{"Success":true,"Unlocks":[{"ID":5502,"When":1234567899}],"HardcoreUnlocks":[]}"#;

    fn ids(resp: &Response) -> Vec<u64> {
        let v: Value = serde_json::from_slice(&resp.body).unwrap();
        v["Unlocks"].as_array().unwrap().iter().map(|u| u["ID"].as_u64().unwrap()).collect()
    }

    #[test]
    fn what_the_server_said_online_answers_offline() {
        let dir = scratch("keep");
        let online = Mock::new(vec![
            ("achievementsets", Response::ok(SETS)),
            ("startsession", Response::ok(SESSION)),
            ("awardachievement", Response::ok(r#"{"Success":true}"#)),
        ]);
        let offline = Mock::new(vec![]);
        let none = Pending::default();
        let sets = req("r=achievementsets&u=Alex&t=Tk&m=0123abcd");
        let session = req("r=startsession&u=Alex&t=Tk&g=1234&h=0&m=0123abcd&l=12.5");
        // Never online for this game: offline stays offline.
        assert!(exchange(&offline, &dir, &account(), &none, &sets).failed());
        assert_eq!(exchange(&online, &dir, &account(), &none, &sets), Response::ok(SETS));
        assert_eq!(ids(&exchange(&online, &dir, &account(), &none, &session)), vec![5502]);
        let from_cache = exchange(&offline, &dir, &account(), &none, &sets);
        assert_eq!(from_cache.status, 200);
        assert_eq!(serde_json::from_slice::<Value>(&from_cache.body).unwrap()["Title"], "Sample Game");
        // An unlock the server confirmed is known offline next time.
        exchange(
            &online,
            &dir,
            &account(),
            &none,
            &req("r=awardachievement&u=Alex&t=Tk&a=5501&h=0&m=0123abcd&v=x"),
        );
        assert_eq!(ids(&exchange(&offline, &dir, &account(), &none, &session)), vec![5502, 5501]);
        // One still waiting for the server counts too, online and offline, and only for its game.
        let mut waiting = Pending {
            username: "Alex".into(),
            unlocks: Vec::new(),
        };
        waiting.add(5503, "0123ABCD", 1, false);
        waiting.add(9999, "ffff", 1, false);
        assert_eq!(ids(&exchange(&offline, &dir, &account(), &waiting, &session)), vec![5502, 5501, 5503]);
        assert_eq!(ids(&exchange(&online, &dir, &account(), &waiting, &session)), vec![5502, 5503]);
    }

    /// Hardcore offline: rc_client in Hardcore only counts the session's hardcore unlocks, so an unlock earned in
    /// Hardcore (waiting, or confirmed with h=1) must show there too, else it would pop up and be sent a second time.
    #[test]
    fn a_hardcore_unlock_counts_as_hardcore_offline_too() {
        let dir = scratch("hardcore");
        let hard = |resp: &Response| -> Vec<u64> {
            let v: Value = serde_json::from_slice(&resp.body).unwrap();
            v["HardcoreUnlocks"].as_array().unwrap().iter().map(|u| u["ID"].as_u64().unwrap()).collect()
        };
        let online = Mock::new(vec![("startsession", Response::ok(SESSION)), ("awardachievement", Response::ok(r#"{"Success":true}"#))]);
        let offline = Mock::new(vec![]);
        let none = Pending::default();
        let session = req("r=startsession&u=Alex&t=Tk&g=1234&h=1&m=0123abcd&l=12.5");
        assert!(hard(&exchange(&online, &dir, &account(), &none, &session)).is_empty());
        exchange(&online, &dir, &account(), &none, &req("r=awardachievement&u=Alex&t=Tk&a=5501&h=1&m=0123abcd&v=x"));
        exchange(&online, &dir, &account(), &none, &req("r=awardachievement&u=Alex&t=Tk&a=5504&h=0&m=0123abcd&v=x"));
        let kept = exchange(&offline, &dir, &account(), &none, &session);
        assert_eq!(hard(&kept), vec![5501], "the hardcore one, not the softcore one");
        assert_eq!(ids(&kept), vec![5502, 5501, 5504], "both count in softcore");
        let mut waiting = Pending { username: "Alex".into(), unlocks: Vec::new() };
        waiting.add(5505, "0123abcd", 1, true);
        waiting.add(5506, "0123abcd", 1, false);
        assert_eq!(hard(&exchange(&offline, &dir, &account(), &waiting, &session)), vec![5501, 5505]);
        // The same unlock earned again in Hardcore goes as hardcore.
        waiting.add(5506, "0123abcd", 2, true);
        assert!(waiting.unlocks.iter().find(|u| u.id == 5506).unwrap().hardcore);
        // A file from before Hardcore reads as softcore.
        let old: Pending = serde_json::from_str(r#"{"username":"Alex","unlocks":[{"id":1,"hash":"ab","when":3}]}"#).unwrap();
        assert!(!old.unlocks[0].hardcore);
    }

    #[test]
    fn a_token_login_without_network_uses_the_saved_account() {
        let dir = scratch("login");
        let offline = Mock::new(vec![]);
        let r = exchange(&offline, &dir, &account(), &Pending::default(), &req("r=login2&u=Alex&t=Tk"));
        let v: Value = serde_json::from_slice(&r.body).unwrap();
        assert_eq!((v["Success"].as_bool(), v["Token"].as_str()), (Some(true), Some("Tk")));
        // A password login (Settings) is never answered for the server, nor is a refused token.
        assert!(exchange(&offline, &dir, &account(), &Pending::default(), &req("r=login2&u=Alex&p=pw")).failed());
        let refused = Mock::new(vec![(
            "login2",
            Response {
                status: 401,
                body: br#"{"Success":false,"Code":"invalid_credentials"}"#.to_vec(),
            },
        )]);
        assert_eq!(
            exchange(&refused, &dir, &account(), &Pending::default(), &req("r=login2&u=Alex&t=Old")).status,
            401
        );
        // Anything else is passed through as it came.
        assert!(exchange(&offline, &dir, &account(), &Pending::default(), &req("r=ping&u=Alex&t=Tk&g=1")).failed());
    }

    #[test]
    fn waiting_unlocks_belong_to_one_account_and_go_when_sent() {
        let dir = scratch("pending");
        let mut p = Pending::load(&dir, "Alex");
        assert!(p.unlocks.is_empty());
        p.add(5501, "abc", 10, false);
        p.add(5501, "abc", 11, false);
        p.add(5502, "abc", 12, false);
        assert_eq!(p.unlocks.len(), 2, "the same unlock once");
        p.save(&dir);
        assert_eq!(Pending::load(&dir, "Alex"), p);
        assert!(Pending::load(&dir, "Someone").unlocks.is_empty(), "not sent with another account's token");
        assert!(p.remove(5501) && !p.remove(5501));
        p.remove(5502);
        p.save(&dir);
        assert!(!Pending::path_for(&dir, "Alex").exists(), "nothing left, no file");
        assert_eq!(param("r=login2&u=Alex&t=Tk", "u"), Some("Alex"));
        assert_eq!(param("r=login2&u=Alex", "t"), None);
    }

    fn named(name: &str) -> Account {
        Account { username: name.into(), token: format!("Tk-{name}"), display_name: String::new(), hardcore: false }
    }

    /// Two accounts on one handheld. B signing in and earning offline never drops A's unlocks waiting for the server, and
    /// B never sees A's unlocks offline, neither in a session nor in the list from the kept session. Before, B's save
    /// replaced the one `pending.json`, and an offline start of B answered with A's session.
    #[test]
    fn waiting_unlocks_and_offline_sessions_stay_with_their_account() {
        let dir = scratch("accounts");
        let (a, b) = (named("Alpha"), named("Bravo"));
        let mut waiting_a = Pending::load(&dir, "Alpha");
        waiting_a.add(5503, "0123abcd", 10, false);
        waiting_a.save(&dir);
        let mut waiting_b = Pending::load(&dir, "Bravo");
        assert!(waiting_b.unlocks.is_empty(), "B has none of A's");
        waiting_b.add(7001, "ffff", 11, false);
        waiting_b.save(&dir);
        assert_eq!(Pending::load(&dir, "Alpha").ids_for("0123abcd"), vec![5503], "A's unlock still waits for A");
        assert_eq!(Pending::load(&dir, "alpha").ids_for("0123abcd"), vec![5503], "by user name in any case");

        let ach = |id: u32| format!(r#"{{"ID":{id},"Title":"A{id}","Description":"Do it.","Points":5,"Author":"Dev","BadgeName":"b","Flags":3,"MemAddr":"0=1","Created":1,"Modified":1}}"#);
        let sets = format!(
            r#"{{"Success":true,"GameId":1234,"Title":"Sample Game","ConsoleId":4,"ImageIconUrl":"","Sets":[{{"AchievementSetId":1,"GameId":1234,"Title":"Sample Game","Type":"core","ImageIconUrl":"","Achievements":[{},{},{}],"Leaderboards":[]}}]}}"#,
            ach(5501),
            ach(5502),
            ach(5503)
        );
        let online = Mock::new(vec![("achievementsets", Response::ok(sets)), ("startsession", Response::ok(SESSION))]);
        let offline = Mock::new(vec![]);
        let none = Pending::default();
        let session = |who: &str| req(&format!("r=startsession&u={who}&t=Tk&g=1234&h=0&m=0123abcd&l=12.5"));
        exchange(&online, &dir, &a, &none, &req("r=achievementsets&u=Alpha&t=Tk&m=0123abcd"));
        assert_eq!(ids(&exchange(&online, &dir, &a, &none, &session("Alpha"))), vec![5502]);
        assert_eq!(ids(&exchange(&offline, &dir, &a, &none, &session("Alpha"))), vec![5502], "A offline: A's session");
        assert!(exchange(&offline, &dir, &b, &none, &session("Bravo")).failed(), "B offline: never A's unlocks");
        // The list from the kept session: the achievements for everyone, the unlocks of the asking account only.
        let list_a = load_game_set_from_offline(&dir, "0123abcd", Some(&Pending::load(&dir, "Alpha"))).unwrap();
        let list_b = load_game_set_from_offline(&dir, "0123abcd", Some(&Pending::load(&dir, "Bravo"))).unwrap();
        assert_eq!((list_a.game_id, list_a.total()), (list_b.game_id, 3));
        let unlocked = |s: &crate::achievements::snapshot::GameSet| s.achievements.iter().filter(|t| t.is_unlocked()).count();
        assert_eq!(unlocked(&list_a), 2, "A's session unlock and A's waiting one");
        assert_eq!(unlocked(&list_b), 0);
        assert_eq!(load_game_set_from_offline(&dir, "0123abcd", None).map(|s| unlocked(&s)), Some(0), "signed out: none");
    }

    /// What was kept before every account had a folder (`pending.json`, the session in `offline/<hash>.json`) goes to the
    /// first account that asks for it, and to no other: its waiting unlocks are sent by their own account only, and moved
    /// into its folder at the next save.
    #[test]
    fn what_was_kept_before_goes_to_its_own_account_only() {
        let dir = scratch("legacy");
        std::fs::create_dir_all(super::super::dir(&dir).join("offline")).unwrap();
        std::fs::write(Pending::path(&dir), r#"{"username":"Alpha","unlocks":[{"id":5503,"hash":"0123abcd","when":3}]}"#).unwrap();
        std::fs::write(kept_path(&dir, "0123abcd"), format!(r#"{{"sets":{SETS},"session":{SESSION}}}"#)).unwrap();
        assert!(Pending::load(&dir, "Bravo").unlocks.is_empty(), "not B's");
        let session = |who: &str| req(&format!("r=startsession&u={who}&t=Tk&g=1234&h=0&m=0123abcd&l=12.5"));
        let offline = Mock::new(vec![]);
        let waiting = Pending::load(&dir, "Alpha");
        assert_eq!(waiting.ids_for("0123abcd"), vec![5503]);
        assert_eq!(ids(&exchange(&offline, &dir, &named("Alpha"), &waiting, &session("Alpha"))), vec![5502, 5503], "A asked first: A's");
        assert!(exchange(&offline, &dir, &named("Bravo"), &Pending::default(), &session("Bravo")).failed(), "never B's after that");
        waiting.save(&dir);
        assert!(!Pending::path(&dir).exists(), "moved into A's own file");
        assert_eq!(Pending::load(&dir, "Alpha").ids_for("0123abcd"), vec![5503]);
    }
}
