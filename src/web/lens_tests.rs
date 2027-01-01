//! The Lens builder's endpoints over a real socket, with a stand-in App that keeps the real `Desk` and the real
//! `curator.json`.

use std::sync::atomic::Ordering;

use super::super::tests::{rig, Answer, Rig};
use super::*;
use crate::curator::{Catalog, Features, SystemName, UserState};

/// What the App holds, and where it saves.
struct Pocket {
    desk: Desk,
    prefs: Prefs,
    index: Option<Arc<Index>>,
    data: std::path::PathBuf,
    playing: bool,
    waiting: bool,
    restoring: bool,
    /// The App's loop does not take edits.
    stuck: bool,
}

impl Pocket {
    fn publish(&mut self, shared: &Shared) {
        self.desk.publish(shared, &Now { index: self.index.as_ref(), prefs: &self.prefs, playing: self.playing, waiting: self.waiting, restoring: self.restoring });
    }
}

struct Bench {
    r: Rig,
    pocket: Arc<Mutex<Pocket>>,
    cookie: String,
    csrf: String,
}

fn game(name: &str, family: &str, work: Option<&str>) -> Features {
    let facets = vec![(Facet::System, "gba".into(), "gba".into()), (Facet::Family, family.to_lowercase(), family.into())];
    Features { system: "gba".into(), path: format!("/roms/gba/{name}.gba").into(), name: name.into(), work: work.map(str::to_string), facets, ..Default::default() }
}

fn index(games: Vec<Features>) -> Arc<Index> {
    let gba = SystemName { id: "gba".into(), name: "Game Boy Advance".into(), short: "GBA".into() };
    Arc::new(Index::build(Arc::new(Catalog::build(games, vec![gba])), UserState::default()))
}

/// Two racing games and a sports game.
fn three() -> Arc<Index> {
    index(vec![game("Apex", "Racing", None), game("Bolt", "Racing", None), game("Court", "Sports", None)])
}

fn filter(facet: &str, key: &str, mark: &str) -> Value {
    json!({ "facet": facet, "key": key, "mark": mark })
}

const SPORTS_OUT: [&str; 3] = ["family", "sports", "exclude"];

fn sports_out() -> Value {
    filter(SPORTS_OUT[0], SPORTS_OUT[1], SPORTS_OUT[2])
}

fn once(n: u32) -> String {
    format!("{n:032x}")
}

impl Bench {
    /// A Pocket with one shelf "Mine": GBA, without a value this library doesn't have.
    fn new(name: &str) -> Bench {
        let r = rig(name, false);
        let mut lens = Lens::default();
        lens.toggle(Facet::System, "gba");
        let ix = three();
        lens.set(ix.facet(Facet::Family), "old", Mark::Excluded);
        let data = r.shared.data_dir.clone();
        let mut prefs = Prefs { lens: true, ..Prefs::load(&data) };
        prefs.edit(&data, |p| p.add_shelf("Mine", lens)).unwrap();
        let pocket = Pocket { desk: Desk::default(), prefs, index: Some(ix), data, playing: false, waiting: false, restoring: false, stuck: false };
        let pocket = Arc::new(Mutex::new(pocket));
        let (app, shared) = (pocket.clone(), Arc::downgrade(&r.shared));
        *r.shared.edits.lock().unwrap() = Some(Box::new(move |e, reply| {
            let (mut p, shared) = (app.lock().unwrap(), shared.upgrade().unwrap());
            let Edit::Lens(ask) = e else { panic!("another edit") };
            if p.stuck || !reply.claim() {
                return false;
            }
            p.publish(&shared);
            let Pocket { desk, prefs, data, .. } = &mut *p;
            ask.answer(desk.answer(&ask.question, &shared, prefs, data).0);
            p.publish(&shared);
            reply.send(Ok(())).is_ok()
        }));
        let (cookie, csrf) = r.pair();
        let b = Bench { r, pocket, cookie, csrf };
        b.on(|_| {});
        b
    }

    /// Something happens on the Pocket, and its loop turns once.
    fn on(&self, change: impl FnOnce(&mut Pocket)) {
        let mut p = self.pocket.lock().unwrap();
        change(&mut p);
        p.publish(&self.r.shared);
    }

    fn get(&self, path: &str) -> Answer {
        self.r.req("GET", path, &[("Cookie", &self.cookie)], b"")
    }

    fn post(&self, path: &str, body: &Value) -> Answer {
        self.r.req("POST", path, &[("Cookie", &self.cookie), ("X-CSRF-Token", &self.csrf)], body.to_string().as_bytes())
    }

    fn gen(&self) -> String {
        self.get("/api/status").json()["lens"]["gen"].as_str().unwrap().to_string()
    }

    /// The reference of the shelf called `name`.
    fn reference(&self, name: &str) -> String {
        let shelves = self.get("/api/library").json()["shelves"].clone();
        shelves.as_array().unwrap().iter().find(|s| s["name"] == name).unwrap_or_else(|| panic!("{name} in {shelves}"))["ref"].as_str().unwrap().to_string()
    }

    /// A save with these fields for the generation of now.
    fn save(&self, n: u32, fields: Value) -> (u16, Value) {
        let mut body = json!({ "gen": self.gen(), "once": once(n) });
        body.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
        let a = self.post("/api/lens/shelf", &body);
        (a.status, a.json())
    }

    fn check(&self, gen: &str, n: u32) -> Value {
        self.post("/api/lens/saved", &json!({ "gen": gen, "once": once(n) })).json()
    }

    /// The shelves on the card, by name.
    fn card(&self) -> Vec<String> {
        Prefs::load(&self.r.shared.data_dir).shelves.into_iter().map(|s| s.name).collect()
    }
}

fn refused(answer: (u16, Value), status: u16, code: &str) {
    assert_eq!((answer.0, answer.1["code"].as_str()), (status, Some(code)), "{}", answer.1);
}

#[test]
fn the_builder_gets_its_filters_counts_and_games() {
    let b = Bench::new("lens-read");
    let reference = b.reference("Mine");
    let v = b.get(&format!("/api/lens?shelf={reference}")).json();
    assert_eq!((v["libraryTotal"].as_u64(), v["shelfCount"].as_u64(), v["lensOn"].as_bool()), (Some(3), Some(1), Some(true)));
    let family = v["facets"].as_array().unwrap().iter().find(|f| f["id"] == "family").unwrap();
    assert_eq!(family["values"], json!([{ "key": "racing", "label": "Racing" }, { "key": "sports", "label": "Sports" }]));
    assert_eq!(v["shelf"]["ref"], json!(reference));
    assert_eq!(v["shelf"]["marks"], json!([filter("system", "gba", "include")]));
    assert_eq!(v["shelf"]["missing"], json!([filter("family", "old", "exclude")]), "a filter this library has no game for is shown, not lost");
    assert!(b.get("/api/lens").json()["shelf"].is_null());

    let gen = b.gen();
    let q = b.post("/api/lens/query", &json!({ "gen": gen, "ref": reference, "facet": "family", "set": [sports_out()] })).json();
    assert_eq!((&q["total"], &q["suggestedName"]), (&json!(2), &json!("GBA · not Sports")));
    assert_eq!((&q["order"], &q["counts"], &q["taken"], &q["live"]), (&json!(["racing", "sports"]), &json!([2, 0]), &json!([0, 1]), &json!(2)));
    assert!(q["facets"].as_array().unwrap().contains(&json!({ "id": "family", "live": true })));
    let all = b.post("/api/lens/query", &json!({ "gen": gen, "facet": null, "set": [] })).json();
    assert_eq!((&all["total"], &all["suggestedName"], &all["order"]), (&json!(3), &json!(""), &json!([])));
    let out = b.post("/api/lens/query", &json!({ "gen": gen, "facet": null, "set": [sports_out()] })).json();
    assert_eq!(out["suggestedName"], json!("Not Sports"), "a shelf that only excludes names what it leaves out");
    let unknown = b.post("/api/lens/query", &json!({ "gen": gen, "facet": null, "set": [filter("family", "old", "exclude")] })).json();
    assert_eq!(unknown["suggestedName"], json!(""), "a filter this library has no game for is not \"All games\"");

    let g = b.post("/api/lens/games", &json!({ "gen": gen, "facet": "family", "set": [sports_out()], "order": "name", "offset": 1 })).json();
    assert_eq!((&g["total"], &g["offset"]), (&json!(2), &json!(1)));
    let rows = g["games"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!((&rows[0]["name"], &rows[0]["systemName"], &rows[0]["status"]), (&json!("Bolt"), &json!("Game Boy Advance"), &json!("not_started")));
}

/// Sixty at a time, together as many as were counted; a game owned twice is one, in the count and in the list.
#[test]
fn the_pages_add_up_to_the_count() {
    let b = Bench::new("lens-pages");
    let mut games: Vec<Features> = (0..61).map(|i| game(&format!("Game {i:02}"), "Racing", None)).collect();
    games.extend([game("Twin A", "Racing", Some("twin")), game("Twin B", "Racing", Some("twin"))]);
    b.on(|p| {
        p.index = Some(index(games));
        p.prefs.merge_versions = true;
    });
    let ask = |offset: usize| b.post("/api/lens/games", &json!({ "gen": b.gen(), "facet": null, "set": [], "order": "name", "offset": offset }));
    let total = b.post("/api/lens/query", &json!({ "gen": b.gen(), "facet": null, "set": [] })).json()["total"].as_u64().unwrap();
    assert_eq!(total, 62);
    let pages: Vec<usize> = [0, 60, 62].map(|o| ask(o).json()["games"].as_array().unwrap().len()).to_vec();
    assert_eq!(pages, [60, 2, 0]);
    assert_eq!(ask(63).status, 400);
}

#[test]
fn a_shelf_is_made_and_changed_and_keeps_what_the_page_cannot_show() {
    let b = Bench::new("lens-save");
    let new = json!({ "new": true, "set": [filter("system", "gba", "include"), sports_out()], "name": "  GBA   races ", "order": "year", "pinned": false, "turnOnLens": false });
    let (status, a) = b.save(1, new);
    assert_eq!((status, &a["ok"], &a["ref"]), (200, &json!(true), &json!(b.reference("GBA races"))));
    let saved = Prefs::load(&b.r.shared.data_dir).shelves.into_iter().find(|s| s.name == "GBA races").unwrap();
    assert_eq!((saved.order, saved.pinned), (Order::Year, false));
    assert_eq!((saved.lens.keys(Facet::System), saved.lens.excluded_keys(Facet::Family)), (&["gba".to_string()][..], &["sports".to_string()][..]));

    // Its filters and its name at once: still the same shelf, one change further.
    let was = b.reference("Mine");
    let (status, a) = b.save(2, json!({ "ref": was, "set": [filter("system", "gba", "off"), filter("family", "racing", "include")], "name": "Races" }));
    assert_eq!(status, 200, "{a}");
    let id = |r: &str| r.rsplit_once('.').unwrap().0.to_string();
    assert_eq!(id(a["ref"].as_str().unwrap()), id(&was));
    let saved = Prefs::load(&b.r.shared.data_dir).shelves.into_iter().find(|s| s.name == "Races").unwrap();
    assert_eq!(saved.lens.excluded_keys(Facet::Family), ["old"], "the filter without a game here is still there");
    assert!(saved.lens.keys(Facet::System).is_empty() && saved.pinned);
}

#[test]
fn a_shelf_that_changed_or_went_is_not_overwritten() {
    let b = Bench::new("lens-conflict");
    let old = b.reference("Mine");
    let change = |n, r: &str| b.save(n, json!({ "ref": r, "set": [sports_out()] }));
    b.on(|p| p.prefs.shelves[0].pinned = false);
    refused(change(1, &old), 409, "changed");
    refused({ let a = b.get(&format!("/api/lens?shelf={old}")); (a.status, a.json()) }, 409, "changed");
    // Gone, and one of the same name and filters made anew: another shelf.
    let now = b.reference("Mine");
    let twin = b.pocket.lock().unwrap().prefs.shelves[0].clone();
    b.on(|p| p.prefs.shelves.clear());
    refused(change(2, &now), 409, "gone");
    b.on(|p| p.prefs.shelves.push(twin));
    refused(change(3, &now), 409, "gone");
    refused(change(4, "0"), 409, "reload");
    refused(change(5, &format!("other.{}", now.split_once('.').unwrap().1)), 409, "reload");
    // Neither a new shelf nor one that is there, or both.
    refused(b.save(6, json!({ "set": [], "name": "X" })), 409, "reload");
    refused(b.save(7, json!({ "new": true, "ref": now, "set": [], "name": "X" })), 400, "invalid");
    assert!(b.card().iter().all(|n| n == "Mine"), "nothing was written: {:?}", b.card());
}

/// Between the count on the page and the save the library changed, or the Pocket is not ready: nothing is written, and the
/// same request later neither.
#[test]
fn a_save_for_another_library_or_a_pocket_that_is_not_ready_writes_nothing() {
    let b = Bench::new("lens-gen");
    let old = b.gen();
    let new = |gen: &str, n: u32| {
        let a = b.post("/api/lens/shelf", &json!({ "gen": gen, "once": once(n), "new": true, "set": [], "name": "New" }));
        (a.status, a.json())
    };
    b.on(|p| p.index = Some(three()));
    refused(new(&old, 1), 409, "gen");
    let old = b.gen();
    b.on(|p| p.prefs.merge_versions ^= true);
    refused(new(&old, 2), 409, "gen");

    let gen = b.gen();
    b.on(|p| p.playing = true);
    refused(new(&gen, 3), 503, "playing");
    b.on(|p| (p.playing, p.restoring) = (false, true));
    refused(new(&gen, 4), 503, "restoring");
    b.on(|p| (p.restoring, p.waiting) = (false, true));
    let waits = new(&b.gen(), 5);
    assert_eq!(waits.1["waiting"], json!(true));
    refused(waits, 503, "indexing");
    refused({ let a = b.get("/api/lens"); (a.status, a.json()) }, 503, "indexing");
    b.on(|p| (p.waiting, p.index) = (false, None));
    refused(new(&b.gen(), 6), 503, "indexing");
    b.on(|p| p.index = Some(three()));
    // Refused while the game ran: the same request afterwards is still refused.
    refused(new(&gen, 3), 503, "playing");
    assert_eq!(b.check(&gen, 3), json!({ "state": "refused", "code": "playing" }));
    assert_eq!(b.card(), ["Mine"]);

    // A bundle's restore replaces the files on a worker.
    let restore = b.r.shared.migration_restore_lock.lock().unwrap();
    b.on(|_| {});
    refused(new(&b.gen(), 7), 503, "restoring");
    drop(restore);
    assert_eq!(new(&b.gen(), 8).0, 200);
}

#[test]
fn one_press_writes_once_and_check_again_never_writes() {
    let b = Bench::new("lens-once");
    let gen = b.gen();
    let new = |n: u32, name: &str| b.save(n, json!({ "new": true, "set": [], "name": name }));
    let first = new(1, "One");
    assert_eq!(first.0, 200);
    assert_eq!(new(1, "One"), first, "the same request again: the same answer");
    assert_eq!(b.check(&gen, 1)["state"], "saved");
    assert_eq!(b.card(), ["Mine", "One"]);
    // Asked before it came: it is not taken any more.
    assert_eq!(b.check(&gen, 2), json!({ "state": "not_saved" }));
    refused(new(2, "Two"), 409, "spent");
    // The App never took it, and the page asks: the same mark stays the only one.
    b.pocket.lock().unwrap().stuck = true;
    refused(new(3, "Three"), 429, "busy");
    b.pocket.lock().unwrap().stuck = false;
    assert_eq!(b.check(&gen, 3), json!({ "state": "not_saved" }));
    refused(new(3, "Three"), 409, "spent");
    // The shelf is deleted and its answer long forgotten: the old request does not bring it back.
    b.on(|p| {
        let data = p.data.clone();
        p.prefs.edit(&data, |p| p.shelves.retain(|s| s.name == "Mine")).unwrap();
    });
    (10..27).for_each(|n| refused(new(n, "mine"), 409, "name_taken"));
    refused(new(1, "One"), 409, "spent");
    assert_eq!(b.check(&gen, 1), json!({ "state": "spent" }));
    assert_eq!(b.check("other-1", 1), json!({ "state": "restarted" }));
    assert_eq!(b.card(), ["Mine"]);
}

#[test]
fn a_run_ends_before_its_marks_are_forgotten() {
    let b = Bench::new("lens-run");
    let gen = b.gen();
    let mut p = b.pocket.lock().unwrap();
    let Pocket { desk, prefs, data, .. } = &mut *p;
    let save = |n: u32| -> Question { Question::Save(Box::new(serde_json::from_value(json!({ "gen": gen, "once": once(n), "new": true, "set": [], "name": "" })).unwrap())) };
    for n in 0..USED_MAX as u32 {
        desk.answer(&save(n), &b.r.shared, prefs, data);
    }
    let late = desk.answer(&save(0), &b.r.shared, prefs, data).0;
    assert_eq!(late, Outcome::Refused(Refusal::Reload));
    p.publish(&b.r.shared);
    drop(p);
    assert_ne!(b.gen().split_once('-').unwrap().0, gen.split_once('-').unwrap().0);
    assert_eq!(b.save(1, json!({ "new": true, "set": [], "name": "After" })).0, 200, "and the next run saves");
}

#[test]
fn names_room_the_lens_switch_and_the_card_are_looked_at_before_a_save() {
    let b = Bench::new("lens-limits");
    let new = |n: u32, name: &str| b.save(n, json!({ "new": true, "set": [], "name": name }));
    refused(new(1, "mine"), 409, "name_taken");
    let long = "x".repeat(SHELF_NAME_MAX + 1);
    for (n, name) in ["", "  ", "a\u{200b}b", "a\nb", long.as_str()].into_iter().enumerate() {
        refused(new(10 + n as u32, name), 400, "invalid");
    }
    refused(b.save(20, json!({ "new": true, "set": [] })), 400, "invalid");

    b.on(|p| p.prefs.lens = false);
    refused(new(2, "Off"), 409, "lens_off");
    assert!(!Prefs::load(&b.r.shared.data_dir).shelves.iter().any(|s| s.name == "Off"));
    assert_eq!(b.save(3, json!({ "new": true, "set": [], "name": "On", "turnOnLens": true })).0, 200);
    assert!(Prefs::load(&b.r.shared.data_dir).lens);

    // The card refuses: the shelves are as before, here and on the page.
    let data = std::mem::replace(&mut b.pocket.lock().unwrap().data, "/dev/null/nowhere".into());
    refused(new(4, "Lost"), 500, "card");
    b.pocket.lock().unwrap().data = data;
    assert_eq!(b.get("/api/library").json()["shelves"].as_array().unwrap().len(), 2);

    b.on(|p| (0..SHELVES_MAX - 3).for_each(|i| { p.prefs.add_shelf(&format!("Shelf {i}"), Lens::default()); }));
    assert_eq!(new(5, "The last").0, 200);
    refused(new(6, "One more"), 409, "full");
    assert_eq!(b.save(7, json!({ "ref": b.reference("Mine"), "pinned": false })).0, 200, "a full list can still be changed");
}

#[test]
fn only_filters_the_lens_has_are_taken() {
    let b = Bench::new("lens-filters");
    let ask = |set: Value| b.post("/api/lens/query", &json!({ "gen": b.gen(), "facet": null, "set": set })).status;
    let (long, wide) = ("k".repeat(KEY_MAX + 1), "k".repeat(KEY_MAX));
    assert_eq!(ask(json!([filter("family", &wide, "include")])), 200, "a value no game has is a filter all the same");
    for (what, set) in [
        ("no such group", json!([filter("colour", "red", "include")])),
        ("a group the Lens doesn't show", json!([filter("stickers", "1", "include")])),
        ("a long key", json!([filter("family", &long, "include")])),
        ("no key", json!([filter("family", "", "include")])),
        ("a control character", json!([filter("family", "a\u{7}", "include")])),
        ("one value twice", json!([sports_out(), filter("family", "sports", "include")])),
        ("no such mark", json!([filter("family", "sports", "maybe")])),
        ("a field too many", json!([{ "facet": "family", "key": "sports", "mark": "off", "x": 1 }])),
        ("too many", (0..=MARKS_MAX).map(|i| filter("family", &format!("v{i}"), "exclude")).collect()),
    ] {
        assert_eq!(ask(set), 400, "{what}");
    }
    assert_eq!(ask(json!([filter("stickers", "1", "off")])), 200, "one can always be taken away");
    let twice = format!(r#"{{"gen":"{0}","gen":"{0}","facet":null,"set":[]}}"#, b.gen());
    assert_eq!(b.r.req("POST", "/api/lens/query", &[("Cookie", &b.cookie), ("X-CSRF-Token", &b.csrf)], twice.as_bytes()).status, 400, "a field twice");
}

#[test]
fn the_routes_keep_every_guard_and_status_answers_in_a_game() {
    let b = Bench::new("lens-guards");
    let origin = format!("http://{}", b.r.addr);
    let body = json!({ "gen": b.gen(), "once": once(1), "new": true, "set": [], "name": "X", "facet": null }).to_string();
    let private = |a: &Answer, status: u16, what: &str| {
        assert_eq!(a.status, status, "{what}");
        assert_eq!(a.header("cache-control").as_deref(), Some("no-store"), "{what}");
    };
    private(&b.r.req("GET", "/api/lens", &[], b""), 401, "vocabulary");
    private(&b.get("/api/lens"), 200, "vocabulary");
    private(&b.r.raw(b"GET /api/lens HTTP/1.1\r\nHost: evil.example\r\n\r\n"), 421, "another host");
    for path in ["/api/lens/query", "/api/lens/games", "/api/lens/shelf", "/api/lens/saved"] {
        let post = |headers: &[(&str, &str)], body: &[u8]| b.r.req("POST", path, headers, body);
        let (cookie, token) = (("Cookie", b.cookie.as_str()), ("X-CSRF-Token", b.csrf.as_str()));
        private(&post(&[token], body.as_bytes()), 401, path);
        private(&post(&[cookie], body.as_bytes()), 403, path);
        private(&post(&[cookie, token, ("Origin", "http://evil.example")], body.as_bytes()), 403, path);
        private(&post(&[cookie, token, ("Origin", &origin)], b"{}"), 400, path);
        private(&post(&[cookie, token], &vec![b' '; http::MAX_JSON as usize + 1]), 413, path);
    }
    let gen = b.gen();
    {
        // One count and one save at a time.
        let _count = b.r.shared.lens_turns.count.lock().unwrap();
        let _save = b.r.shared.lens_turns.save.lock().unwrap();
        let q = b.post("/api/lens/query", &json!({ "gen": gen, "facet": null, "set": [] }));
        private(&q, 429, "a second count");
        assert_eq!((q.json()["code"].as_str(), q.header("retry-after").as_deref()), (Some("busy"), Some("2")));
        refused(b.save(2, json!({ "new": true, "set": [], "name": "X" })), 429, "busy");
        assert_eq!(b.get("/api/status").status, 200);
    }
    b.r.shared.game_running.store(true, Ordering::Relaxed);
    b.on(|p| (p.playing, p.index) = (true, None));
    let status = b.get("/api/status").json()["lens"].clone();
    assert_eq!((&status["state"], &status["waiting"]), (&json!("playing"), &json!(false)));
    let a = b.get("/api/lens");
    assert_eq!((a.status, &a.json()["playing"]), (503, &json!(true)));
    assert_eq!(b.card(), ["Mine"]);
}

/// The Lens's own name goes to the page in the Pocket's language and is kept as the Pocket keeps it; a typed one stays.
#[test]
fn the_suggested_name_follows_the_language() {
    // A family no game is called like: the learned game names are one set for the whole process (`i18n::learn_names`),
    // other tests add to it (a game "Sports"), and a name is never translated.
    let ix = index(vec![game("Court", "Extreme sports", None)]);
    let mut lens = Lens::default();
    lens.toggle(Facet::Family, "extreme sports");
    let _de = i18n::for_this_thread(i18n::Lang::De);
    let german = suggestion(&lens, &ix);
    assert_ne!(german, "Extreme sports");
    assert_eq!(stored_name(german.clone(), &lens, &ix), "Extreme sports");
    assert_eq!(stored_name("Sports night".into(), &lens, &ix), "Sports night");
    let shelf = SmartShelf { name: "Extreme sports".into(), lens, pinned: true, order: Order::Name, tags: Vec::new() };
    assert_eq!(shown_name(&shelf, Some(&ix)), german);
}
