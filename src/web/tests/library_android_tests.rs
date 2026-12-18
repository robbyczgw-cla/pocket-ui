//! The library in the browser (filters, favourite, play status, note, rating) against a running server whose App stand-in
//! writes what arrives into the same files the Pocket keeps (`favorites.json`, `library.json`), and the companion's
//! Android port and what its Saves tab says (its address plan: `tests.rs`, beside Linux's, for the made-up addresses).

use super::*;
use crate::library_meta::{LibraryMeta, Status};

/// A rig with three GBA games whose App stand-in applies every edit with the functions `App::web_apply` uses, so what
/// the browser sets is in the Pocket's files and comes back in the next list.
fn library_rig(name: &str) -> (Rig, String, String) {
    let r = rig(name, false);
    for game in ["Golden Sun (USA).gba", "Metroid Fusion (USA).gba"] {
        std::fs::write(r.root.join("roms/gba").join(game), b"rom").unwrap();
    }
    let data = r.shared.data_dir.clone();
    let seen = r.edits.clone();
    *r.shared.edits.lock().unwrap() = Some(Box::new(move |e, tx| {
        seen.lock().unwrap().push(e.clone());
        let io = |r: std::io::Result<()>| r.map_err(|e| e.to_string());
        let result = match e {
            Edit::Favorite { system, name, path, on } => {
                // As the App does it (`app_web::web_apply`): saved, or the browser hears why not.
                crate::favorites::Favorites::load(&data).set_saved(&system, &name, &path, on).map(|_| ()).map_err(|e| e.to_string())
            }
            Edit::Status { path, status } => io(LibraryMeta::load(&data).set_status(&path, status)),
            Edit::Note { path, note } => io(LibraryMeta::load(&data).set_note(&path, &note)),
            Edit::Rating { path, rating } => io(LibraryMeta::load(&data).set_rating(&path, rating)),
            _ => Ok(()),
        };
        tx.send(result).is_ok()
    }));
    let (cookie, csrf) = r.pair();
    (r, cookie, csrf)
}

fn names(list: &serde_json::Value) -> Vec<String> {
    list["games"].as_array().unwrap().iter().map(|g| g["name"].as_str().unwrap().to_string()).collect()
}

/// A player stars, sorts and notes games from the browser: each change is in the Pocket's files at once, and every list
/// (a system, all games, favourites) narrows by status, favourites and name from them. Red before: `/api/games` had no
/// filters (`st`, `fav`, `find` were ignored and every list came back whole), and the library had no counts by status.
#[test]
fn library_filters_follow_what_the_browser_changed_in_the_pocket_files() {
    let (r, cookie, csrf) = library_rig("web-lib-filters");
    let get = |path: &str| r.req("GET", path, &[("Cookie", &cookie)], b"");
    let post = |route: &str, json: String| r.req("POST", route, &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], json.as_bytes());
    let all = get("/api/games?system=gba").json();
    assert_eq!(names(&all), ["Advance Wars", "Golden Sun", "Metroid Fusion"]);
    let id = |name: &str| all["games"].as_array().unwrap().iter().find(|g| g["name"] == name).unwrap()["id"].as_str().unwrap().to_string();
    let (wars, sun, metroid) = (id("Advance Wars"), id("Golden Sun"), id("Metroid Fusion"));
    let rom = |file: &str| r.root.join("roms/gba").join(file);

    assert_eq!(post("/api/game/favorite", format!(r#"{{"id":"{sun}","on":true}}"#)).status, 200);
    assert_eq!(post("/api/game/status", format!(r#"{{"id":"{sun}","status":"playing"}}"#)).status, 200);
    assert_eq!(post("/api/game/status", format!(r#"{{"id":"{metroid}","status":"completed"}}"#)).status, 200);
    assert_eq!(post("/api/game/rating", format!(r#"{{"id":"{metroid}","rating":5}}"#)).status, 200);
    let script = r#"<script>alert(\"x\")</script> & <img src=x onerror=alert(1)>"#;
    assert_eq!(post("/api/game/note", format!(r#"{{"id":"{wars}","note":"{script}"}}"#)).status, 200);

    // The Pocket's own files hold it (what the shelf, the game card and Curator read).
    let data = r.shared.data_dir.clone();
    assert!(crate::favorites::Favorites::load(&data).contains(&rom("Golden Sun (USA).gba")));
    assert!(!crate::favorites::Favorites::load(&data).contains(&rom("Metroid Fusion (USA).gba")));
    let meta = LibraryMeta::load(&data);
    assert_eq!(meta.status(&rom("Golden Sun (USA).gba")), Status::Playing);
    assert_eq!(meta.status(&rom("Metroid Fusion (USA).gba")), Status::Completed);
    assert_eq!(meta.get(&rom("Metroid Fusion (USA).gba")).rating, 5);
    assert_eq!(meta.get(&rom("Advance Wars (USA).gba")).note, r#"<script>alert("x")</script> & <img src=x onerror=alert(1)>"#.chars().take(crate::library_meta::NOTE_MAX).collect::<String>());
    // Each reached the App as its own edit, in order.
    let kinds: Vec<&str> = r.edits.lock().unwrap().iter().map(|e| match e {
        Edit::Favorite { .. } => "favorite",
        Edit::Status { .. } => "status",
        Edit::Rating { .. } => "rating",
        Edit::Note { .. } => "note",
        _ => "other",
    }).collect();
    assert_eq!(kinds, ["favorite", "status", "status", "rating", "note"]);

    // Filters on a system's list, alone and together.
    assert_eq!(names(&get("/api/games?system=gba&st=playing").json()), ["Golden Sun"]);
    assert_eq!(names(&get("/api/games?system=gba&st=completed").json()), ["Metroid Fusion"]);
    assert_eq!(names(&get("/api/games?system=gba&st=not_started").json()), ["Advance Wars"]);
    assert_eq!(names(&get("/api/games?system=gba&fav=1").json()), ["Golden Sun"]);
    let none = get("/api/games?system=gba&fav=1&st=completed").json();
    assert_eq!(none["total"], 0, "a favourite that is not completed: nothing");
    assert_eq!(names(&get("/api/games?system=gba&find=METRO").json()), ["Metroid Fusion"], "any case");
    assert_eq!(names(&get("/api/games?system=gba&find=sun%20golden").json()), ["Golden Sun"], "every word, any order");
    assert_eq!(get("/api/games?system=gba&find=zelda").json()["total"], 0);
    // All games, and filters alone, read the whole library; the total is the filtered one.
    let every = get("/api/games?all=1").json();
    assert_eq!((every["title"].as_str(), every["total"].as_u64()), (Some("All games"), Some(3)));
    assert_eq!(names(&get("/api/games?st=completed").json()), ["Metroid Fusion"]);
    assert_eq!(names(&get("/api/games?favorites=1&st=playing").json()), ["Golden Sun"], "the favourites' list narrows too");
    // The library counts games by status.
    let lib = get("/api/library").json();
    assert_eq!(lib["games"], 3);
    assert_eq!((lib["statuses"]["playing"].as_u64(), lib["statuses"]["completed"].as_u64(), lib["statuses"]["not_started"].as_u64()), (Some(1), Some(1), Some(1)));

    // Undone from the browser: off the list at once.
    assert_eq!(post("/api/game/favorite", format!(r#"{{"id":"{sun}","on":false}}"#)).status, 200);
    assert_eq!(get("/api/games?system=gba&fav=1").json()["total"], 0);
    assert!(!crate::favorites::Favorites::load(&data).contains(&rom("Golden Sun (USA).gba")));

    // The note comes back as JSON text, never as markup: the page puts it in with textContent.
    let game = get(&format!("/api/game?id={wars}"));
    assert!(game.header("content-type").unwrap().starts_with("application/json"), "{:?}", game.header("content-type"));
    assert_eq!(game.header("x-content-type-options").as_deref(), Some("nosniff"));
    assert!(game.json()["note"].as_str().unwrap().starts_with("<script>"), "kept as the player typed it");
    assert!(!super::super::assets::APP_JS.contains("innerHTML") && !super::super::assets::SAVES_JS.contains("innerHTML"));
}

/// What a browser may not do with the library: an unknown status or game, a path for an id, another site's page, an
/// endless filter. Nothing of it reaches the App.
#[test]
fn library_edits_and_filters_refuse_what_is_not_a_game_or_a_status() {
    let (r, cookie, csrf) = library_rig("web-lib-refuse");
    let get = |path: &str| r.req("GET", path, &[("Cookie", &cookie)], b"");
    let post = |route: &str, json: &str| r.req("POST", route, &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], json.as_bytes());
    assert_eq!(get("/api/games?system=gba&st=won").status, 400, "an unknown status is refused, never read as any");
    assert_eq!(get("/api/games?st=").status, 400, "no list and no filter: which list?");
    assert_eq!(get("/api/games?system=..%2F..%2Fetc").status, 404);
    let long = "a".repeat(5000);
    assert_eq!(get(&format!("/api/games?all=1&find={long}")).json()["total"], 0, "a long filter is cut, not an error");
    for id in ["0000000000000000", "../../etc/passwd", "", "roms/gba/Golden Sun (USA).gba"] {
        let body = format!(r#"{{"id":"{id}","on":true}}"#);
        assert_eq!(post("/api/game/favorite", &body).status, 404, "{id}");
        let body = format!(r#"{{"id":"{id}","status":"playing"}}"#);
        assert_eq!(post("/api/game/status", &body).status, 404, "{id}");
    }
    let sun = get("/api/games?system=gba&find=golden").json()["games"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(post("/api/game/status", &format!(r#"{{"id":"{sun}","status":"backlog"}}"#)).status, 400);
    // Another program on the same address but another port is another site.
    let other_port = format!("http://{}:{}", r.addr.ip(), r.addr.port().wrapping_add(1).max(1));
    let star = r.req("POST", "/api/game/favorite", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf), ("Origin", &other_port)], format!(r#"{{"id":"{sun}","on":true}}"#).as_bytes());
    assert_eq!(star.status, 403, "{}", String::from_utf8_lossy(&star.body));
    assert!(r.edits.lock().unwrap().is_empty(), "nothing reached the App: {:?}", r.edits.lock().unwrap());
    let same = format!("http://{}", r.addr);
    let star = r.req("POST", "/api/game/favorite", &[("Cookie", &cookie), ("X-CSRF-Token", &csrf), ("Origin", &same)], format!(r#"{{"id":"{sun}","on":true}}"#).as_bytes());
    assert_eq!(star.status, 200, "the page's own origin, port and all");
}

/// The companion's port: 80 on a handheld's own system, 8080 where an app may open no port below 1024 (Android).
#[test]
fn the_port_is_one_an_android_app_may_open() {
    assert_eq!(super::super::PORT, if cfg!(target_os = "android") { 8080 } else { 80 });
    assert!(cfg!(not(target_os = "android")) || super::super::PORT >= 1024);
}

/// In Android's handheld view the Saves tab names Settings › System › Save backup, and no save is listed, downloaded or
/// replaced beside the games (Android's player keeps them in its own folder). Linux lists them as before.
#[test]
fn android_saves_tab_points_to_save_backup_and_touches_no_file() {
    const CHILD: &str = "POCKETUI_TEST_ANDROID_WEB_SAVES";
    if std::env::var_os(CHILD).is_some() {
        let r = rig("web-android-saves", false);
        let (cookie, csrf) = r.pair();
        let get = |path: &str| r.req("GET", path, &[("Cookie", &cookie)], b"");
        let id = get("/api/games?system=gba").json()["games"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(get("/api/saves/all").json(), serde_json::json!({ "android": true }));
        assert_eq!(get(&format!("/api/saves?id={id}")).json(), serde_json::json!({ "android": true }));
        let dl = get(&format!("/api/saves/file?id={id}&name=Advance%20Wars%20(USA).srm"));
        assert_eq!(dl.status, 409);
        assert!(dl.json()["error"].as_str().unwrap().contains("Save backup"));
        let put = r.req("POST", &format!("/api/saves/upload?id={id}&name=Advance%20Wars%20(USA).srm"), &[("Cookie", &cookie), ("X-CSRF-Token", &csrf)], b"save");
        assert_eq!(put.status, 409);
        assert!(!r.root.join("roms/gba/Advance Wars (USA).srm").exists(), "nothing written beside the game");
        // The library itself works as on Linux.
        assert_eq!(get("/api/library").status, 200);
        println!("android saves ok");
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["web::tests::library_android_tests::android_saves_tab_points_to_save_backup_and_touches_no_file", "--exact", "--nocapture"])
        .env(CHILD, "1")
        .env(crate::device::ANDROID_PROFILE_ENV, "1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && stdout.contains("android saves ok"), "{stdout}\n{}", String::from_utf8_lossy(&out.stderr));
    // And the page says where they are instead of an empty list.
    assert!(super::super::assets::SAVES_JS.contains("Settings › System › Save backup"));
    // On Linux the lists are the saves'.
    let r = rig("web-linux-saves", false);
    let (cookie, _) = r.pair();
    let all = r.req("GET", "/api/saves/all", &[("Cookie", &cookie)], b"").json();
    assert!(all.get("android").is_none() && all.get("saves").is_some(), "{all}");
}
