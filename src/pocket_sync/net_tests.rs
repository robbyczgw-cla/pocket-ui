//! Pockets as folders on one machine, each with its service on 127.0.0.1: pairing, signatures, and the stories of
//! docs/SYNC-OWN.md over real connections, with the record and the files checked as a player would find them.

use super::*;
use crate::testutil::TestDir;

struct Pocket {
    _dir: TestDir,
    roms: PathBuf,
    store: Arc<Store>,
    svc: Arc<Service>,
    busy: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    port: u16,
}

/// A made-up key of the player for a test's Android Pocket: 16 hex letters of the game's path and system.
pub(super) fn test_key() -> super::super::KeyFn {
    Arc::new(|p: &Path, system: &str| {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (p, system).hash(&mut h);
        Some(format!("{:016x}", h.finish()))
    })
}

impl Pocket {
    fn new(name: &str) -> Pocket {
        Pocket::made(name, false)
    }

    /// Android's handheld view: games in `ROMs/`, saves in the player's `files/saves/<key>/` (`Layout::android`).
    fn android(name: &str) -> Pocket {
        Pocket::made(name, true)
    }

    fn made(name: &str, android: bool) -> Pocket {
        let dir = TestDir::new(&format!("psync-{name}"));
        let roms = dir.join(if android { "ROMs" } else { "roms" });
        std::fs::create_dir_all(&roms).unwrap();
        let data = dir.join("data/pocket-sync");
        let me = Me::load_or_new(&data, Some(name)).unwrap();
        let layout = if android {
            Layout::android(vec![roms.clone()], dir.join("files/saves"), dir.join("files/sync-backups"), test_key())
        } else {
            Layout::beside(roms.clone())
        };
        let store = Arc::new(Store::new(data, layout, me));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let busy = Arc::new(AtomicBool::new(false));
        let b = busy.clone();
        let svc = Arc::new(Service::new(store.clone(), Box::new(move || b.load(Ordering::Relaxed)), port));
        let stop = Arc::new(AtomicBool::new(false));
        let (s2, st2) = (svc.clone(), stop.clone());
        std::thread::spawn(move || serve(listener, s2, st2));
        Pocket { _dir: dir, roms, store, svc, busy, stop, port }
    }

    /// Android: the player's `saves`.
    fn dir_saves(&self) -> PathBuf {
        self.store.layout.keyed().map(|k| k.saves.clone()).unwrap()
    }

    fn addr(&self) -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], self.port))
    }

    /// A game file, or a save where this Pocket keeps it (on Android: by its game's key).
    fn write(&self, rel: &str, bytes: &[u8]) {
        let p = self.store.layout.file(rel).unwrap_or_else(|| self.roms.join(rel));
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn read(&self, rel: &str) -> Option<Vec<u8>> {
        std::fs::read(self.store.layout.file(rel).unwrap_or_else(|| self.roms.join(rel))).ok()
    }

    fn copies(&self, rel: &str) -> Vec<Vec<u8>> {
        self.store.copies(rel).into_iter().map(|(p, _)| std::fs::read(p).unwrap()).collect()
    }

    /// Shows a code, `other` pairs with it.
    fn pair_with(&self, other: &Pocket) {
        let p = Pairing::new().unwrap();
        let code = p.code.clone();
        *other.svc.pairing.lock().unwrap() = Some(p);
        let mut peers = self.svc.peers.lock().unwrap();
        pair(&self.store, &mut peers, other.addr(), &code, self.port).unwrap();
        // The other side reloads nothing: it stored this Pocket when it answered.
    }

    fn peer(&self, other: &Pocket) -> Peer {
        self.svc.peers.lock().unwrap().get(&other.store.me.id).cloned().unwrap()
    }

    fn sync(&self, other: &Pocket) -> Result<Report, SyncError> {
        let b = self.busy.clone();
        sync_with(&self.store, &self.peer(other), &move || b.load(Ordering::Relaxed))
    }

    /// The player keeps what is in the save's place now: the "Two versions" page moves the copies to the backup folder.
    fn choose_current(&self, rel: &str) {
        self.store.index();
        self.store.clear_copies(rel);
        self.store.chose(rel);
    }

    /// The player keeps the copy: it replaces the save, the old save goes to the backup folder.
    fn choose_copy(&self, rel: &str) {
        self.store.index();
        let (copy, _) = self.store.copies(rel).remove(0);
        let bytes = std::fs::read(&copy).unwrap();
        std::fs::remove_file(&copy).unwrap();
        self.store.clear_copies(rel);
        self.write(rel, &bytes);
        self.store.chose(rel);
    }
}

impl Drop for Pocket {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn paired(a: &Pocket, b: &Pocket) {
    a.pair_with(b);
}

#[test]
fn pairing_takes_the_code_once_and_counts_wrong_tries() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    let p = Pairing::new().unwrap();
    assert_eq!(p.code.len(), 6);
    let code = p.code.clone();
    *b.svc.pairing.lock().unwrap() = Some(p);
    let mut peers = Peers::default();
    let wrong = if code == "000000" { "000001" } else { "000000" };
    assert_eq!(pair(&a.store, &mut peers, b.addr(), wrong, a.port), Err(SyncError::Unpaired));
    assert_eq!(b.svc.pairing.lock().unwrap().as_ref().unwrap().tries_left, PAIRING_TRIES - 1);
    let peer = pair(&a.store, &mut peers, b.addr(), &code, a.port).unwrap();
    assert_eq!(peer.name, "B");
    assert!(b.svc.pairing.lock().unwrap().is_none(), "one code, one Pocket");
    assert_eq!(*b.svc.paired.lock().unwrap(), Some("A".to_string()));
    assert_eq!(pair(&a.store, &mut peers, b.addr(), &code, a.port), Err(SyncError::Unpaired));
    // Both keep the same key; B knows where A's service is.
    let there = b.svc.peers.lock().unwrap().get(&a.store.me.id).cloned().unwrap();
    assert_eq!(there.key, peer.key);
    assert_eq!(there.addr, a.addr().to_string());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(b.store.dir.join("peers.json")).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "the keys are readable by root only");
    }
    // Stored and read back.
    assert_eq!(Peers::load(&a.store.dir).get(&b.store.me.id).map(|p| p.key), Some(peer.key));
}

#[test]
fn a_pocket_paired_from_this_side_can_start_a_sync_too() {
    // Found on an RG35XX Plus (18.11.2026): the Plus paired with a computer from a second process while its service
    // ran; the computer's sync to the Plus was refused (401) because the running service still knew no Pockets.
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    let p = Pairing::new().unwrap();
    let code = p.code.clone();
    *b.svc.pairing.lock().unwrap() = Some(p);
    // Pairing written to the card only, not to A's running service.
    let mut on_card = Peers::load(&a.store.dir);
    pair(&a.store, &mut on_card, b.addr(), &code, a.port).unwrap();
    assert!(a.svc.peers.lock().unwrap().0.is_empty());
    b.write("gba/G.srm", b"from b");
    let r = b.sync(&a).unwrap();
    assert_eq!(r.sent, ["gba/G.srm"]);
    assert_eq!(a.read("gba/G.srm").as_deref(), Some(&b"from b"[..]));
}

#[test]
fn an_expired_or_spent_code_pairs_nobody() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    let mut p = Pairing::new().unwrap();
    p.until = Instant::now() - Duration::from_secs(1);
    let code = p.code.clone();
    *b.svc.pairing.lock().unwrap() = Some(p);
    assert_eq!(pair(&a.store, &mut Peers::default(), b.addr(), &code, a.port), Err(SyncError::Unpaired));
}

#[test]
fn requests_without_the_key_are_refused_and_answers_are_checked() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    let mut stranger = a.peer(&b);
    stranger.key = [7; 32];
    assert_eq!(sync_with(&a.store, &stranger, &|| false), Err(SyncError::Unpaired));
    // Forgotten there: refused too.
    b.svc.forget(&a.store.me.id).unwrap();
    assert_eq!(a.sync(&b), Err(SyncError::Unpaired));
}

#[test]
fn a_path_from_the_network_is_data() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    let peer = a.peer(&b);
    let c = Conn { peer: &peer, me: &a.store.me.id };
    for rel in ["../../etc/passwd.srm", "/etc/x.srm", "gba/x.exe"] {
        let t = format!("/file?rel={}&vv=A:1&mtime=0&expect=none", pct_encode(rel));
        assert_eq!(c.call("PUT", &t, b"x").unwrap().0, 400, "{rel}");
        assert_eq!(c.call("GET", &format!("/file?rel={}", pct_encode(rel)), b"").unwrap().0, 400, "{rel}");
    }
    assert!(!b.roms.parent().unwrap().join("etc").exists());
}

#[test]
fn only_home_networks_may_connect() {
    // Built from numbers: a home network, Tailscale's range (100.64/10), loopback, link-local, IPv6 local ranges.
    let v4 = |a, b, c, d| IpAddr::from([a, b, c, d]);
    let v6 = |s: u16| IpAddr::from([s, 0, 0, 0, 0, 0, 0, 1]);
    for ok in [v4(192, 168, 1, 20), v4(10, 1, 2, 3), v4(172, 20, 0, 1), v4(100, 64, 9, 9), v4(127, 0, 0, 1), v4(169, 254, 1, 1), v6(0xfe80), v6(0xfd7a)] {
        assert!(peer_allowed(ok), "{ok}");
    }
    for no in [v4(8, 8, 8, 8), v4(100, 128, 0, 1), v4(172, 32, 0, 1), v6(0x2001)] {
        assert!(!peer_allowed(no), "{no}");
    }
}

#[test]
fn a_game_whose_saves_romm_owns_is_left_out_both_ways() {
    // RomM save sync owns Golden Sun on A (`romm_saves`): Pocket Sync neither gives A's save away nor writes B's on A.
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    for p in [&a, &b] {
        p.write("gba/Golden Sun.gba", b"gs rom");
        p.write("gb/Tetris.gb", b"tetris rom");
    }
    a.write("gba/Golden Sun.srm", b"A's run");
    a.write("gba/Golden Sun.rtc", b"A's clock");
    b.write("gba/Golden Sun.srm", b"B's run");
    a.write("gb/Tetris.srm", b"tetris");
    a.store.set_owned_elsewhere(golden_sun());
    assert_eq!(owned_key("GBA/Golden Sun.SRM"), "gba/golden sun");
    let r = a.sync(&b).unwrap();
    assert_eq!(r.sent, ["gb/Tetris.srm"], "only the game Pocket Sync owns: {r:?}");
    assert!(r.asked.is_empty() && r.fetched.is_empty(), "{r:?}");
    assert_eq!(a.read("gba/Golden Sun.srm").as_deref(), Some(&b"A's run"[..]), "B's save never lands on A");
    assert_eq!(b.read("gba/Golden Sun.srm").as_deref(), Some(&b"B's run"[..]), "A's never lands on B");
    assert!(b.read("gba/Golden Sun.rtc").is_none());
    // RomM save sync off again: the game is Pocket Sync's like every other.
    a.store.set_owned_elsewhere(Default::default());
    let r = a.sync(&b).unwrap();
    assert_eq!(r.asked.len(), 1, "both played: one question, as for any game: {r:?}");
}

#[test]
fn a_local_restore_of_a_game_romm_owns_books_nothing_and_never_fails() {
    // Older saves restores a RomM game's save while Pocket Sync is on: Pocket Sync keeps no record of that game, and
    // its bookkeeping must not fail the restore (a failed hook leaves the journal, which would stop every start).
    let a = Pocket::new("A");
    a.write("gba/Golden Sun.gba", b"gs rom");
    a.write("gba/Golden Sun.srm", b"restored");
    a.store.set_owned_elsewhere(golden_sun());
    let file = a.roms.join("gba/Golden Sun.srm");
    let r: Result<(), String> = a.store.run_local_restore(&[file.as_path()], || "conflict".to_string(), |e| e, || false, |commit| commit());
    assert_eq!(r, Ok(()));
}

fn golden_sun() -> HashSet<String> {
    ["gba/golden sun".to_string()].into_iter().collect()
}

/// Two paired Pockets with Golden Sun played on both and Tetris on A.
fn golden_sun_and_tetris() -> (Pocket, Pocket) {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    for p in [&a, &b] {
        p.write("gba/Golden Sun.gba", b"gs rom");
        p.write("gb/Tetris.gb", b"tetris rom");
    }
    a.write("gba/Golden Sun.srm", b"A's run");
    b.write("gba/Golden Sun.srm", b"B's run");
    a.write("gb/Tetris.srm", b"tetris");
    (a, b)
}

/// The saves as they were at the start: nothing has moved.
fn nothing_moved(a: &Pocket, b: &Pocket, when: &str) {
    assert_eq!(a.read("gba/Golden Sun.srm").as_deref(), Some(&b"A's run"[..]), "{when}");
    assert_eq!(b.read("gba/Golden Sun.srm").as_deref(), Some(&b"B's run"[..]), "{when}");
    assert_eq!(a.read("gb/Tetris.srm").as_deref(), Some(&b"tetris"[..]), "{when}");
    assert!(b.read("gb/Tetris.srm").is_none(), "{when}");
    assert!(a.copies("gba/Golden Sun.srm").is_empty() && b.copies("gba/Golden Sun.srm").is_empty(), "{when}");
}

/// What B gets from A when it asks for the index, for Golden Sun's save, and to write one there; true: not now.
fn asks(peer: &Peer, me: &str) -> Vec<(&'static str, bool, String)> {
    let c = Conn { peer, me };
    let file = format!("/file?rel={}", pct_encode("gba/Golden Sun.srm"));
    let write = format!("{file}&vv={me}:9&mtime=0&expect={}", sha256_hex(b"A's run"));
    let mut out = Vec::new();
    for (kind, method, target, body) in [("index", "GET", "/index", &b""[..]), ("read", "GET", &file, b""), ("write", "PUT", &write, b"B's run")] {
        match c.call(method, target, body) {
            // Its 423: closed.
            Err(SyncError::Busy) => out.push((kind, true, "busy".to_string())),
            // The index says it in its answer.
            Ok((st, _, body)) => {
                let busy = kind == "index" && st == 200 && serde_json::from_slice::<Value>(&body).is_ok_and(|v| v["busy"] == json!(true) && v["saves"] == json!([]));
                out.push((kind, busy, format!("{st} {}", String::from_utf8_lossy(&body))));
            }
            // No answer at all is none that lets anything through.
            Err(_) => {}
        }
    }
    out
}

/// The newest list is in: Tetris goes over, Golden Sun stays RomM's on both sides.
fn only_tetris_moves(a: &Pocket, b: &Pocket, when: &str) {
    let r = a.sync(b).unwrap();
    assert_eq!(r.sent, ["gb/Tetris.srm"], "{when}: {r:?}");
    let r = b.sync(a).unwrap();
    assert!(r.sent.is_empty() && r.fetched.is_empty() && r.asked.is_empty(), "{when}: {r:?}");
    assert_eq!(b.read("gb/Tetris.srm").as_deref(), Some(&b"tetris"[..]), "{when}");
    assert_eq!(a.read("gba/Golden Sun.srm").as_deref(), Some(&b"A's run"[..]), "{when}");
    assert_eq!(b.read("gba/Golden Sun.srm").as_deref(), Some(&b"B's run"[..]), "{when}");
}

#[test]
fn nothing_moves_until_the_newest_list_is_in() {
    let (a, b) = golden_sun_and_tetris();
    let b_asks = b.peer(&a);
    let closed = |when: &str| {
        assert_eq!(a.sync(&b), Err(SyncError::Busy), "{when}: A asks nobody");
        assert_eq!(b.sync(&a), Err(SyncError::Busy), "{when}: A answers nobody");
        let answers = asks(&b_asks, &b.store.me.id);
        assert!(answers.len() == 3 && answers.iter().all(|(_, busy, _)| *busy), "{when}: {answers:?}");
        nothing_moved(&a, &b, when);
    };
    let old = a.store.await_owned();
    closed("RomM has not said which games are its own");
    let new = a.store.await_owned();
    assert!(!a.store.set_owned_if_newest(old, HashSet::new()), "an older list changes nothing");
    closed("only an older list came");
    assert!(a.store.set_owned_if_newest(new, golden_sun()));
    only_tetris_moves(&a, &b, "the newest list is in");
}

/// A new list begins while the thread of an older one is putting its games in, in both orders. From the moment the new
/// one has begun until it is in, a real peer gets "busy" for everything it asks.
#[test]
fn a_newer_list_closes_the_store_while_an_older_one_is_going_in() {
    use std::sync::mpsc::{channel, Receiver, Sender};
    for opened_before in [false, true] {
        for old_first in [true, false] {
            let when = format!("opened before: {opened_before}, the older list first: {old_first}");
            let (a, b) = golden_sun_and_tetris();
            if opened_before {
                a.store.set_owned_elsewhere(HashSet::new());
            }
            let old = a.store.await_owned();
            // Each step tells the test that it was reached and holds until the test lets it go on.
            let (at_tx, at): (Sender<OwnedStep>, Receiver<OwnedStep>) = channel();
            let (go, go_rx): (Sender<()>, Receiver<()>) = channel();
            let gate = Mutex::new((at_tx, go_rx));
            *a.store.owned_step.lock().unwrap() = Some(Arc::new(move |step| {
                let gate = gate.lock().unwrap();
                gate.0.send(step).unwrap();
                gate.1.recv().unwrap();
            }));
            let long = crate::testutil::timeout(Duration::from_secs(20));
            let store = a.store.clone();
            let mut older = None;
            if old_first {
                let store = store.clone();
                older = Some(std::thread::spawn(move || store.set_owned_if_newest(old, HashSet::new())));
                assert_eq!(at.recv_timeout(long), Ok(OwnedStep::Checked), "{when}");
            }
            let newer = { let store = store.clone(); std::thread::spawn(move || store.await_owned()) };
            if old_first {
                // Where the new list could begin beside the older one's lock, it says so now; else the older one goes on first.
                match at.recv_timeout(Duration::from_millis(200)) {
                    Ok(step) => assert_eq!(step, OwnedStep::Begun, "{when}"),
                    Err(_) => {
                        go.send(()).unwrap();
                        assert_eq!(at.recv_timeout(long), Ok(OwnedStep::Begun), "{when}");
                    }
                }
            } else {
                assert_eq!(at.recv_timeout(long), Ok(OwnedStep::Begun), "{when}");
            }
            // The new list has begun: B asks from here on, again and again.
            let stop = Arc::new(AtomicBool::new(false));
            let (said_tx, said) = channel();
            let (peer, me, stop2) = (b.peer(&a), b.store.me.id.clone(), stop.clone());
            let b_asks = std::thread::spawn(move || {
                let mut all = Vec::new();
                while !stop2.load(Ordering::Relaxed) {
                    let answers = asks(&peer, &me);
                    all.extend(answers);
                    let _ = said_tx.send(());
                }
                all
            });
            // No answer comes while the step holds the lock; its missing is no fault, only what an answer says is.
            let _ = said.recv_timeout(Duration::from_secs(1));
            *a.store.owned_step.lock().unwrap() = None;
            go.send(()).unwrap();
            let between = newer.join().unwrap();
            let older = older.map_or_else(|| store.set_owned_if_newest(old, HashSet::new()), |t| t.join().unwrap());
            assert_eq!(older, old_first, "{when}: the older list counts only where it was in before the new one began");
            said.recv_timeout(long).unwrap();
            let newest = store.await_owned();
            assert!(!store.set_owned_if_newest(old, HashSet::new()) && !store.set_owned_if_newest(between, HashSet::new()), "{when}");
            while said.try_recv().is_ok() {}
            said.recv_timeout(long).unwrap();
            stop.store(true, Ordering::Relaxed);
            let answers = b_asks.join().unwrap();
            for kind in ["index", "read", "write"] {
                assert!(answers.iter().any(|(k, _, _)| *k == kind), "{when}: B asked for it ({kind})");
            }
            assert!(answers.iter().all(|(_, busy, _)| *busy), "{when}: {:?}", answers.iter().find(|(_, busy, _)| !busy));
            nothing_moved(&a, &b, &when);
            assert!(store.set_owned_if_newest(newest, golden_sun()), "{when}");
            only_tetris_moves(&a, &b, &when);
        }
    }
}

/// A list that changes while a sync runs ends it, also when the new one is in at once: Golden Sun was packed to be sent
/// before it became RomM's.
#[test]
fn a_sync_under_way_ends_when_the_list_changes() {
    for at in 1..=3 {
        let (a, b) = golden_sun_and_tetris();
        std::fs::remove_file(b.roms.join("gba/Golden Sun.srm")).unwrap();
        let asked = std::cell::Cell::new(0);
        let r = sync_with(&a.store, &a.peer(&b), &|| {
            asked.set(asked.get() + 1);
            if asked.get() == at {
                a.store.set_owned_elsewhere(golden_sun());
            }
            false
        });
        assert_eq!(r, Err(SyncError::Busy), "changed at look {at}");
        assert!(b.read("gba/Golden Sun.srm").is_none(), "changed at look {at}: it is RomM's now");
        assert_eq!(a.sync(&b).unwrap().sent, ["gb/Tetris.srm"], "the next one goes by the new list");
    }
}

/// B asks A for two saves at once, or for one, and a new list begins on A while they are read: B hears "busy" and gets
/// no byte of any save, whether the new list is still awaited or in already when the answer would go out.
#[test]
fn a_list_that_changes_while_saves_are_read_lets_none_of_them_out() {
    let (tetris, golden) = ("gb/Tetris.srm", "gba/Golden Sun.srm");
    let many = json!({"rels": [tetris, golden]}).to_string();
    let one = format!("/file?rel={}", pct_encode(golden));
    let game = "/game?system=gba&stem=Golden%20Sun&ext=srm";
    for applied in [false, true] {
        // The request, and the save after whose read the list changes.
        for (method, target, body, after) in [
            ("POST", "/get-many", many.as_str(), tetris),
            ("POST", "/get-many", many.as_str(), golden),
            ("GET", one.as_str(), "", golden),
        ] {
            let when = format!("{method} {target}, changed after {after}, the new list in: {applied}");
            let (a, b) = golden_sun_and_tetris();
            a.store.set_owned_elsewhere(HashSet::new());
            let read = Arc::new(Mutex::new(Vec::new()));
            let (store, seen) = (Arc::downgrade(&a.store), read.clone());
            *a.store.read_step.lock().unwrap() = Some(Arc::new(move |rel| {
                seen.lock().unwrap().push(rel.to_string());
                let store = store.upgrade().unwrap();
                if rel == after {
                    let list = store.await_owned();
                    if applied {
                        assert!(store.set_owned_if_newest(list, golden_sun()));
                    }
                }
            }));
            let peer = b.peer(&a);
            let c = Conn { peer: &peer, me: &b.store.me.id };
            let answer = c.call(method, target, body.as_bytes()).map(|(st, _, bytes)| (st, String::from_utf8_lossy(&bytes).into_owned()));
            assert_eq!(answer, Err(SyncError::Busy), "{when}");
            assert_eq!(read.lock().unwrap().last().map(String::as_str), Some(after), "{when}: nothing is read after the change");
            // The same in a whole sync that B begins.
            if !applied {
                assert_eq!(b.sync(&a), Err(SyncError::Busy), "{when}");
                let (st, _, body) = c.call("GET", game, b"").unwrap();
                let v: Value = serde_json::from_slice(&body).unwrap();
                assert!(st == 200 && v["busy"] == json!(true) && v["save"].is_null(), "{when}: {v}");
            }
            nothing_moved(&a, &b, &when);
            *a.store.read_step.lock().unwrap() = None;
            a.store.set_owned_elsewhere(golden_sun());
            only_tetris_moves(&a, &b, &when);
        }
    }
}

/// A new list begins while A looks a game up for B, before it knows whose the game is: B hears "busy", also where the
/// look itself ends in a refusal (the game is another owner's by now, the record can't be read). With no change under it,
/// the refusal is the answer.
#[test]
fn a_list_that_changes_during_a_question_about_one_game_is_busy_and_no_refusal() {
    let file = format!("/file?rel={}", pct_encode("gba/Golden Sun.srm"));
    let game = "/game?system=gba&stem=Golden%20Sun&ext=srm";
    for changes in ["not", "begins", "is in already"] {
        for (target, record_unreadable) in [(file.as_str(), false), (game, false), (game, true)] {
            let when = format!("{target}, record unreadable: {record_unreadable}, the list changes: {changes}");
            let (a, b) = golden_sun_and_tetris();
            a.store.set_owned_elsewhere(if changes == "not" { golden_sun() } else { HashSet::new() });
            if record_unreadable {
                std::fs::write(a.store.dir.join("versions.json"), r#"{"format":99,"saves":{}}"#).unwrap();
                assert!(a.store.versions(|_| ()).is_none(), "{when}");
            }
            let (store, steps) = (Arc::downgrade(&a.store), Arc::new(Mutex::new(0)));
            let count = steps.clone();
            *a.store.ask_step.lock().unwrap() = Some(Arc::new(move |_| {
                *count.lock().unwrap() += 1;
                let store = store.upgrade().unwrap();
                if changes != "not" {
                    let list = store.await_owned();
                    if changes == "is in already" {
                        assert!(store.set_owned_if_newest(list, golden_sun()));
                    }
                }
            }));
            let peer = b.peer(&a);
            let answer = Conn { peer: &peer, me: &b.store.me.id }.call("GET", target, b"");
            assert_eq!(*steps.lock().unwrap(), 1, "{when}: let in, and the change came after that");
            match (answer, changes) {
                (Err(SyncError::Busy), "begins" | "is in already") => assert_eq!(target, file, "{when}"),
                (Ok((200, _, body)), "begins" | "is in already") => {
                    let v: Value = serde_json::from_slice(&body).unwrap();
                    assert!(target == game && v["busy"] == json!(true) && v["save"].is_null(), "{when}: {v}");
                }
                (Ok((st, _, body)), "not") => {
                    let want = if target == file { 400 } else if record_unreadable { 409 } else { 200 };
                    assert_eq!(st, want, "{when}");
                    if st == 200 {
                        let v: Value = serde_json::from_slice(&body).unwrap();
                        assert!(v["busy"] == json!(false) && v["owned_elsewhere"] == json!(true) && v["save"].is_null(), "{when}: {v}");
                    }
                }
                (answer, _) => panic!("{when}: {:?}", answer.map(|(st, _, body)| (st, String::from_utf8_lossy(&body).into_owned()))),
            }
        }
    }
}

/// The same under a whole sync: B fetches both games' saves in one bundle and the list changes between the two.
#[test]
fn a_sync_that_fetches_a_bundle_gets_nothing_when_the_other_sides_list_changes() {
    for applied in [false, true] {
        let (a, b) = golden_sun_and_tetris();
        std::fs::remove_file(b.roms.join("gba/Golden Sun.srm")).unwrap();
        a.store.set_owned_elsewhere(HashSet::new());
        let (store, reads) = (Arc::downgrade(&a.store), Arc::new(Mutex::new(0)));
        let count = reads.clone();
        *a.store.read_step.lock().unwrap() = Some(Arc::new(move |_| {
            let mut n = count.lock().unwrap();
            *n += 1;
            if *n == 1 {
                let store = store.upgrade().unwrap();
                let list = store.await_owned();
                if applied {
                    assert!(store.set_owned_if_newest(list, golden_sun()));
                }
            }
        }));
        assert_eq!(b.sync(&a), Err(SyncError::Busy), "the new list in: {applied}");
        assert_eq!(*reads.lock().unwrap(), 1, "the second save is not even read");
        assert!(b.read("gba/Golden Sun.srm").is_none() && b.read("gb/Tetris.srm").is_none(), "the new list in: {applied}");
        a.store.set_owned_elsewhere(golden_sun());
        assert_eq!(b.sync(&a).unwrap().fetched, ["gb/Tetris.srm"], "the next one goes by the new list");
        assert!(b.read("gba/Golden Sun.srm").is_none());
    }
}

/// Older saves restores a game while RomM's list is awaited: it works, the record counts it as the newest play, and
/// once the list is in the other Pocket takes it.
#[test]
fn a_local_restore_works_while_the_list_is_awaited() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    a.write("gba/G.srm", b"earlier");
    a.sync(&b).unwrap();
    a.write("gba/G.srm", b"later");
    a.sync(&b).unwrap();
    let record = || a.store.versions(|v| v.0.get("gba/G.srm").cloned()).unwrap().unwrap();
    let before = record();
    let list = a.store.await_owned();
    let file = a.roms.join("gba/G.srm");
    let r: Result<(), String> = a.store.run_local_restore(&[file.as_path()], || "conflict".to_string(), |e| e, || false, |commit| {
        std::fs::write(&file, b"earlier").unwrap();
        commit()
    });
    assert_eq!(r, Ok(()), "a restore needs no other Pocket");
    let after = record();
    assert_eq!(after.sha, sha256_hex(b"earlier"), "it is in the record");
    assert!(after.vv != before.vv && super::super::le(&before.vv, &after.vv), "as the newest play");
    assert_eq!(a.sync(&b), Err(SyncError::Busy));
    assert_eq!(b.read("gba/G.srm").as_deref(), Some(&b"later"[..]));
    assert!(a.store.set_owned_if_newest(list, golden_sun()));
    assert_eq!(b.sync(&a).unwrap().fetched, ["gba/G.srm"]);
    assert_eq!(b.read("gba/G.srm").as_deref(), Some(&b"earlier"[..]), "the restored save wins there too");
}

#[test]
fn two_pockets_saves_go_both_ways_matched_by_the_game() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    a.write("gba/Pokemon Emerald (USA).gba", b"emerald rom");
    b.write("gba/Emerald.gba", b"emerald rom");
    a.write("gba/Pokemon Emerald (USA).srm", b"emerald save 1");
    a.write("gb/Tetris.gb", b"tetris rom");
    b.write("gb/Tetris.gb", b"tetris rom");
    a.write("gb/Tetris.srm", b"tetris save");
    a.write("gb/Tetris.rtc", b"clock");
    b.write("nes/Mario.nes", b"mario rom");
    b.write("nes/Mario.srm", b"mario save");
    set_mtime(&a.roms.join("gb/Tetris.srm"), 1_794_000_000);
    let r = a.sync(&b).unwrap();
    assert_eq!((r.sent.len(), r.fetched.len(), r.asked.len()), (3, 1, 0), "{r:?}");
    assert_eq!(b.read("gba/Emerald.srm").as_deref(), Some(&b"emerald save 1"[..]), "under B's own name for the game");
    assert_eq!(b.read("gb/Tetris.rtc").as_deref(), Some(&b"clock"[..]));
    assert_eq!(a.read("nes/Mario.srm").as_deref(), Some(&b"mario save"[..]));
    let t = std::fs::metadata(b.roms.join("gb/Tetris.srm")).unwrap().modified().unwrap();
    assert_eq!(t, UNIX_EPOCH + Duration::from_secs(1_794_000_000), "the save's time is kept");
    let r = a.sync(&b).unwrap();
    assert_eq!((r.same, r.sent.len(), r.fetched.len()), (4, 0, 0), "{r:?}");
    // B plays Tetris and starts the next sync itself: A takes it, A's old save is in the backup folder.
    b.write("gb/Tetris.srm", b"tetris save 2");
    let r = b.sync(&a).unwrap();
    assert_eq!(r.sent, ["gb/Tetris.srm"]);
    assert_eq!(a.read("gb/Tetris.srm").as_deref(), Some(&b"tetris save 2"[..]));
    assert_eq!(std::fs::read(a.store.backup_dir().join("gb/Tetris.srm")).unwrap(), b"tetris save");
}

#[test]
fn both_played_one_question_nothing_overwritten_and_the_choice_goes_over() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    a.write("gba/G.gba", b"rom");
    b.write("gba/G.gba", b"rom");
    a.write("gba/G.srm", b"v1");
    a.sync(&b).unwrap();
    a.write("gba/G.srm", b"a plays");
    b.write("gba/G.srm", b"b plays");
    let r = a.sync(&b).unwrap();
    assert_eq!(r.asked, ["gba/G.srm"]);
    assert_eq!(a.read("gba/G.srm").as_deref(), Some(&b"a plays"[..]));
    assert_eq!(b.read("gba/G.srm").as_deref(), Some(&b"b plays"[..]));
    assert_eq!(a.copies("gba/G.srm"), vec![b"b plays".to_vec()]);
    // The copy's name is the one the "Two versions" page reads.
    let (copy, _) = a.store.copies("gba/G.srm").remove(0);
    let name = copy.file_name().unwrap().to_str().unwrap();
    assert_eq!(crate::sync_conflicts::original_name(name).as_deref(), Some("G.srm"));
    // Either side starting again: no second question.
    assert_eq!(b.sync(&a).unwrap().waiting, 1);
    assert_eq!(a.sync(&b).unwrap().waiting, 1);
    assert!(b.copies("gba/G.srm").is_empty());
    // The player keeps B's version on A: it is the save everywhere, A's own goes to the backup folder.
    a.choose_copy("gba/G.srm");
    let r = a.sync(&b).unwrap();
    assert!(r.asked.is_empty() && r.waiting == 0, "{r:?}");
    assert_eq!(a.read("gba/G.srm"), b.read("gba/G.srm"));
    assert_eq!(a.read("gba/G.srm").as_deref(), Some(&b"b plays"[..]));
    assert!(a.copies("gba/G.srm").is_empty());
    // Then A plays on: it goes over without a question.
    a.write("gba/G.srm", b"a plays on");
    assert_eq!(a.sync(&b).unwrap().sent, ["gba/G.srm"]);
    assert_eq!(b.read("gba/G.srm").as_deref(), Some(&b"a plays on"[..]));
}

#[test]
fn keeping_the_own_version_replaces_the_other_there_with_a_backup() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    a.write("gba/G.srm", b"v1");
    a.sync(&b).unwrap();
    a.write("gba/G.srm", b"a plays");
    b.write("gba/G.srm", b"b plays");
    a.sync(&b).unwrap();
    a.choose_current("gba/G.srm");
    assert_eq!(a.sync(&b).unwrap().sent, ["gba/G.srm"]);
    assert_eq!(b.read("gba/G.srm").as_deref(), Some(&b"a plays"[..]));
    assert_eq!(std::fs::read(b.store.backup_dir().join("gba/G.srm")).unwrap(), b"b plays");
}

#[test]
fn nothing_is_written_while_a_game_runs_on_either_side() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    a.write("gba/G.srm", b"v1");
    b.busy.store(true, Ordering::Relaxed);
    assert_eq!(a.sync(&b), Err(SyncError::Busy));
    assert!(b.read("gba/G.srm").is_none());
    b.busy.store(false, Ordering::Relaxed);
    a.busy.store(true, Ordering::Relaxed);
    assert_eq!(a.sync(&b), Err(SyncError::Busy));
    a.busy.store(false, Ordering::Relaxed);
    assert_eq!(a.sync(&b).unwrap().sent, ["gba/G.srm"]);
}

#[test]
fn a_pocket_that_is_off_is_unreachable_and_nothing_changes() {
    let a = Pocket::new("A");
    let b = Pocket::new("B");
    paired(&a, &b);
    a.write("gba/G.srm", b"v1");
    let peer = a.peer(&b);
    drop(b);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(sync_with(&a.store, &peer, &|| false), Err(SyncError::Unreachable));
    assert_eq!(a.read("gba/G.srm").as_deref(), Some(&b"v1"[..]));
}

#[test]
fn three_pockets_no_server_no_false_question_and_one_question_for_independent_play() {
    let (a, b, c) = (Pocket::new("A"), Pocket::new("B"), Pocket::new("C"));
    paired(&a, &b);
    paired(&b, &c);
    paired(&a, &c);
    // A plays, B takes it from A, C from B; A plays on, C takes it from A: no question.
    a.write("gba/G.srm", b"a1");
    b.sync(&a).unwrap();
    c.sync(&b).unwrap();
    a.write("gba/G.srm", b"a2");
    let r = c.sync(&a).unwrap();
    assert_eq!(r.fetched, ["gba/G.srm"]);
    // B, still on a1, meets C: takes a2; the old one does not walk back.
    assert_eq!(b.sync(&c).unwrap().fetched, ["gba/G.srm"]);
    assert_eq!(a.sync(&b).unwrap().same, 1);
    // A and C play apart: one question, whoever meets whom.
    a.write("gba/G.srm", b"a3");
    c.write("gba/G.srm", b"c1");
    assert_eq!(c.sync(&a).unwrap().asked, ["gba/G.srm"]);
    for (x, y) in [(&a, &c), (&b, &a), (&b, &c), (&c, &b), (&a, &b)] {
        let r = x.sync(y).unwrap();
        assert!(r.asked.is_empty(), "{r:?}");
    }
    let open: usize = [&a, &b, &c].iter().map(|p| p.copies("gba/G.srm").len()).sum();
    assert_eq!(open, 1, "exactly one question on all three Pockets");
    // C keeps its own; it reaches everyone without a new question.
    c.choose_current("gba/G.srm");
    for (x, y) in [(&c, &a), (&b, &a), (&b, &c), (&a, &b)] {
        let r = x.sync(y).unwrap();
        assert!(r.asked.is_empty(), "{r:?}");
    }
    for p in [&a, &b, &c] {
        assert_eq!(p.read("gba/G.srm").as_deref(), Some(&b"c1"[..]));
        assert!(p.copies("gba/G.srm").is_empty());
    }
}

#[test]
fn new_play_joins_the_open_question() {
    let (a, b, d) = (Pocket::new("A"), Pocket::new("B"), Pocket::new("D"));
    paired(&a, &b);
    paired(&d, &a);
    a.write("gba/G.srm", b"a1");
    b.write("gba/G.srm", b"b1");
    d.write("gba/G.srm", b"d1");
    assert_eq!(a.sync(&b).unwrap().asked, ["gba/G.srm"]);
    // D played apart too and meets A, which is asking: D's version joins A's question.
    assert_eq!(d.sync(&a).unwrap().offered, ["gba/G.srm"]);
    let mut shown = a.copies("gba/G.srm");
    shown.sort();
    assert_eq!(shown, vec![b"b1".to_vec(), b"d1".to_vec()]);
    // The choice covers all three: D takes it without a question.
    a.choose_current("gba/G.srm");
    assert_eq!(d.sync(&a).unwrap().fetched, ["gba/G.srm"]);
    assert_eq!(a.sync(&b).unwrap().sent, ["gba/G.srm"]);
}

#[test]
fn finding_pockets_on_the_wifi() {
    let a = Pocket::new("A");
    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = sock.local_addr().unwrap();
    let (svc, stop) = (a.svc.clone(), a.stop.clone());
    std::thread::spawn(move || answer_discovery(sock, svc, stop));
    let found = discover(to, Duration::from_millis(600));
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!((found[0].id.as_str(), found[0].name.as_str(), found[0].addr.port(), found[0].pairing), (a.store.me.id.as_str(), "A", a.port, false));
    *a.svc.pairing.lock().unwrap() = Some(Pairing::new().unwrap());
    assert!(discover(to, Duration::from_millis(600))[0].pairing, "a Pocket showing a code says so");
}

#[test]
fn the_device_id_is_made_once_and_names_are_cleaned() {
    let d = TestDir::new("psync-me");
    let me = Me::load_or_new(&d, None).unwrap();
    assert!(super::super::valid_id(&me.id) && me.id.len() == 16);
    assert_eq!(Me::load_or_new(&d, None).unwrap(), me);
    let renamed = Me::load_or_new(&d, Some("Alex's\nPlus")).unwrap();
    assert_eq!((renamed.id.as_str(), renamed.name.as_str()), (me.id.as_str(), "Alex'sPlus"));
    assert_eq!(clean_name("   "), "Pocket");
}

#[test]
fn a_first_sync_of_a_big_library_goes_in_bundles_both_ways() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    for i in 0..150 {
        a.write(&format!("snes/a{i:03}.srm"), format!("a save {i}").as_bytes());
        b.write(&format!("gba/b{i:03}.srm"), format!("b save {i}").as_bytes());
    }
    let r = a.sync(&b).unwrap();
    assert_eq!((r.sent.len(), r.fetched.len(), r.failed.len()), (150, 150, 0));
    for i in [0, 63, 64, 149] {
        assert_eq!(b.read(&format!("snes/a{i:03}.srm")).unwrap(), format!("a save {i}").as_bytes());
        assert_eq!(a.read(&format!("gba/b{i:03}.srm")).unwrap(), format!("b save {i}").as_bytes());
    }
    let r = b.sync(&a).unwrap();
    assert_eq!((r.same, r.sent.len(), r.fetched.len()), (300, 0, 0));
}

/// A first sync of saves for games the other Pocket has under its own names: each save is placed beside its game by
/// the game's CRC. One CRC cache serves the whole bundle and is kept, so every game file there is read once, not
/// once per save (40 saves of 40 games: 40 reads, not 1600), and the next sync reads none.
#[test]
fn saves_placed_by_crc_read_each_game_file_once() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    for i in 0..40 {
        a.write(&format!("gb/g{i:02}.gb"), format!("rom {i}").as_bytes());
        a.write(&format!("gb/g{i:02}.srm"), format!("save {i}").as_bytes());
        b.write(&format!("gb/Game {i:02} (USA).gb"), format!("rom {i}").as_bytes());
    }
    let reads_on_b = || {
        let reads = crate::pocket_sync::GAME_READS.lock().unwrap_or_else(|e| e.into_inner());
        reads.iter().filter(|(p, _)| p.starts_with(&b.roms)).map(|(p, n)| (p.clone(), *n)).collect::<Vec<_>>()
    };
    let r = a.sync(&b).unwrap();
    assert_eq!((r.sent.len(), r.failed.len()), (40, 0), "{r:?}");
    for i in [0, 17, 39] {
        assert_eq!(b.read(&format!("gb/Game {i:02} (USA).srm")).unwrap(), format!("save {i}").as_bytes(), "beside B's game");
    }
    let reads = reads_on_b();
    assert_eq!(reads.len(), 40, "every game of the system looked at");
    assert!(reads.iter().all(|(_, n)| *n == 1), "each game file read once: {reads:?}");
    // The cache was kept: a new save for a game B has none of yet reads nothing again.
    a.write("gb/g40.gb", b"rom 40");
    a.write("gb/g40.srm", b"save 40");
    b.write("gb/Game 40 (USA).gb", b"rom 40");
    let r = a.sync(&b).unwrap();
    assert_eq!(r.sent, ["gb/g40.srm"]);
    assert_eq!(b.read("gb/Game 40 (USA).srm").as_deref(), Some(&b"save 40"[..]));
    let reads = reads_on_b();
    assert_eq!(reads.len(), 41);
    assert!(reads.iter().all(|(_, n)| *n == 1), "nothing read twice: {reads:?}");
}

#[test]
fn a_bundle_from_the_network_is_checked() {
    let parts: [&[u8]; 2] = [b"one", b"three"];
    let b = bundle(&json!({"files": [{"size": 3}, {"size": 5}]}), &parts);
    let (_, got) = unbundle(&b).unwrap();
    assert_eq!(got, parts);
    let mut longer = b.clone();
    longer.push(b'x');
    assert!(unbundle(&longer).is_none(), "bytes left over");
    assert!(unbundle(&b[..b.len() - 1]).is_none(), "cut off");
    assert!(unbundle(b"99999999999\n{}").is_none());
    assert!(unbundle(b"2\n{}").is_none(), "no files list");
}

// The file-fault rule (tests/data_sources.rs, scripts/reader-inventory.py): the paired Pockets, this Pocket's id, a
// question's copy and a save another Pocket asks for, each missing, empty, cut, flipped or in another encoding: no
// panic; a damaged list of Pockets pairs nobody, a damaged id makes a new one, a damaged save is sent as it is.
#[test]
fn file_source_rule_sync_peers_device_copies_and_saves() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    let peers_path = a.store.dir.join("peers.json");
    let peers_seed = std::fs::read(&peers_path).unwrap();
    let put = |p: &Path, bytes: &Option<Vec<u8>>| {
        let _ = std::fs::remove_file(p);
        if let Some(x) = bytes {
            std::fs::write(p, x).unwrap();
        }
    };
    for (label, bytes) in crate::file_faults::faults(&peers_seed) {
        put(&peers_path, &bytes);
        let peers = Peers::load(&a.store.dir);
        if label == "valid" {
            assert_eq!(peers.get(&b.store.me.id).map(|p| p.key), Some(a.peer(&b).key));
        }
    }
    put(&peers_path, &Some(peers_seed));
    let d = TestDir::new("psync-me-faults");
    let me = Me::load_or_new(&d, Some("Plus")).unwrap();
    let me_seed = std::fs::read(d.join("device.json")).unwrap();
    for (label, bytes) in crate::file_faults::faults(&me_seed) {
        put(&d.join("device.json"), &bytes);
        let got = Me::load_or_new(&d, None).unwrap();
        assert!(super::super::valid_id(&got.id), "{label}");
        if label == "valid" {
            assert_eq!(got, me);
        }
    }
    a.write("gba/G.srm", b"the save");
    for (label, bytes) in crate::file_faults::faults(b"the other version") {
        let copy = a.roms.join("gba/G.sync-conflict-20261118-000000-B.srm");
        put(&copy, &bytes);
        let copies = a.store.copies("gba/G.srm");
        assert_eq!(copies.len(), usize::from(bytes.is_some()), "{label}");
        let _ = std::fs::remove_file(&copy);
    }
    let peer = b.peer(&a);
    let c = Conn { peer: &peer, me: &b.store.me.id };
    for (label, bytes) in crate::file_faults::faults(b"the save") {
        put(&a.roms.join("gba/G.srm"), &bytes);
        let (st, _, body) = c.call("GET", "/file?rel=gba/G.srm", b"").unwrap();
        match &bytes {
            None => assert_eq!(st, 404, "{label}"),
            Some(x) => assert_eq!((st, &body), (200, x), "{label}"),
        }
        assert!(b.sync(&a).is_ok(), "{label}");
    }
}

// Over real connections: two games with one file name in two folders keep their own saves,
// and a save never lands on a file the card has in other letters.
#[test]
fn saves_in_two_folders_with_one_name_stay_apart_and_letters_never_collide() {
    let (a, b) = (Pocket::new("A"), Pocket::new("B"));
    paired(&a, &b);
    a.write("gba/A/Game.srm", b"game in A");
    a.write("gba/B/Game.srm", b"game in B");
    b.write("gba/B/Game.srm", b"game in B there");
    let r = a.sync(&b).unwrap();
    assert!(r.asked.contains(&"gba/B/Game.srm".to_string()), "{r:?}");
    assert_eq!(b.read("gba/A/Game.srm").as_deref(), Some(&b"game in A"[..]), "A's own folder, not B's");
    assert_eq!(b.read("gba/B/Game.srm").as_deref(), Some(&b"game in B there"[..]), "nothing overwritten");
    // The other Pocket has "Mario.SRM": a new "Mario.srm" from here does not go over it.
    a.write("nes/Mario.srm", b"from a");
    b.write("nes/Mario.SRM", b"from b");
    a.sync(&b).unwrap();
    assert_eq!(b.read("nes/Mario.SRM").as_deref(), Some(&b"from b"[..]));
}

// Android (0.6.0): the handheld view's player keeps a game's saves in `files/saves/<key>/`, not beside the game. The Linux
// Pocket and the Android one sync as two ROCKNIX Pockets do, every file where its own player reads it; a save of a game the
// Android Pocket doesn't have is nowhere to go there (not a failure), and comes once the game does.
#[test]
fn an_android_pocket_keeps_saves_where_its_player_reads_them_both_ways() {
    let (plus, mini) = (Pocket::new("Plus"), Pocket::android("Mini"));
    paired(&mini, &plus);
    plus.write("gba/Pokemon Emerald (USA).gba", b"emerald rom");
    mini.write("GBA/Emerald.gba", b"emerald rom");
    plus.write("gba/Pokemon Emerald (USA).srm", b"emerald on the plus");
    plus.write("gb/Tetris.gb", b"tetris rom");
    mini.write("gb/Tetris.gb", b"tetris rom");
    mini.write("gb/Tetris.srm", b"tetris on the mini");
    plus.write("nes/Mario.nes", b"mario rom");
    plus.write("nes/Mario.srm", b"mario save");
    // A save in the player's folder whose game is gone from the ROMs folder is not in the index.
    std::fs::create_dir_all(mini.dir_saves().join("0123456789abcdef")).unwrap();
    std::fs::write(mini.dir_saves().join("0123456789abcdef/Gone.srm"), b"x").unwrap();
    let idx: Vec<String> = mini.store.index().into_iter().map(|e| e.rel).collect();
    assert_eq!(idx, ["gb/Tetris.srm"]);

    let r = mini.sync(&plus).unwrap();
    assert_eq!((r.sent.len(), r.fetched.len(), r.failed.len(), r.no_place), (1, 1, 0, 1), "{r:?}");
    let key = (test_key())(&mini.roms.join("GBA/Emerald.gba"), "gba").unwrap();
    assert_eq!(std::fs::read(mini.dir_saves().join(&key).join("Emerald.srm")).unwrap(), b"emerald on the plus", "the player's file for the game");
    assert_eq!(plus.read("gb/Tetris.srm").as_deref(), Some(&b"tetris on the mini"[..]));
    assert!(!mini.roms.join("nes").exists() && !mini.roms.join("GBA/Emerald.srm").exists(), "nothing written beside the games");

    // The Plus starts the next sync: Mario is still nowhere to go, nothing failed; then the Mini gets the game.
    plus.write("gb/Tetris.srm", b"tetris on the plus");
    let r = plus.sync(&mini).unwrap();
    assert_eq!((r.sent.len(), r.failed.len(), r.no_place), (1, 0, 1), "{r:?}");
    assert_eq!(mini.read("gb/Tetris.srm").as_deref(), Some(&b"tetris on the plus"[..]));
    assert_eq!(std::fs::read(mini.store.backup_dir().join("gb/Tetris.srm")).unwrap(), b"tetris on the mini", "the old save in the app's backups");
    mini.write("nes/Super Mario Bros.nes", b"mario rom");
    let r = plus.sync(&mini).unwrap();
    assert_eq!((r.sent, r.no_place), (vec!["nes/Mario.srm".to_string()], 0));
    assert_eq!(mini.read("nes/Super Mario Bros.srm").as_deref(), Some(&b"mario save"[..]), "under the Mini's name for the game");

    // Played on both: the question's copy is beside the player's save, where the "Two versions" page looks.
    mini.write("GBA/Emerald.srm", b"mini plays");
    plus.write("gba/Pokemon Emerald (USA).srm", b"plus plays");
    assert_eq!(mini.sync(&plus).unwrap().asked, ["GBA/Emerald.srm"]);
    let copies = mini.store.copies("GBA/Emerald.srm");
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].0.parent(), Some(mini.dir_saves().join(&key).as_path()));
    let layout = crate::sync_conflicts::android(&mini.dir_saves().parent().unwrap().to_path_buf());
    let groups = crate::sync_conflicts::find(&crate::sync_conflicts::android_roots(&layout), &layout);
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].kind, crate::sync_conflicts::Kind::Save);
    let game = mini.roms.join("GBA/Emerald.gba");
    let games = [crate::sync_conflicts::Game { system: "gba", path: &game }];
    let k = test_key();
    assert_eq!(crate::sync_conflicts::owner_by_key(&groups[0], &games, &layout, k.as_ref()), crate::sync_conflicts::Owner::Game(game.clone()));
    assert_eq!(mini.store.layout.rel_of(&groups[0].original).as_deref(), Some("GBA/Emerald.srm"), "the page's choice reaches the record");
    // The player keeps the Plus's version on the Mini: it goes everywhere, no second question.
    mini.choose_copy("GBA/Emerald.srm");
    let r = mini.sync(&plus).unwrap();
    assert!(r.asked.is_empty() && r.waiting == 0, "{r:?}");
    assert_eq!(plus.read("gba/Pokemon Emerald (USA).srm").as_deref(), Some(&b"plus plays"[..]));
    assert_eq!(mini.read("GBA/Emerald.srm").as_deref(), Some(&b"plus plays"[..]));
}

#[test]
fn local_restore_commits_version_vector_and_pushes_restored_save_to_peers() {
    let a = Pocket::new("restore-a");
    let b = Pocket::new("restore-b");
    a.pair_with(&b);
    a.write("gba/Zelda.gba", b"rom");
    b.write("gba/Zelda.gba", b"rom");
    a.write("gba/Zelda.srm", b"OLD-GOOD");
    let r = a.sync(&b).unwrap();
    assert_eq!(r.sent, ["gba/Zelda.srm"]);

    // Newer play on A syncs to B.
    a.write("gba/Zelda.srm", b"OVERWRITTEN");
    let r = a.sync(&b).unwrap();
    assert_eq!(r.sent, ["gba/Zelda.srm"]);
    assert_eq!(b.read("gba/Zelda.srm").as_deref(), Some(&b"OVERWRITTEN"[..]));

    // Local save-history restore puts OLD-GOOD back on A inside Store::run_local_restore:
    // its version vector increments so B receives OLD-GOOD instead of rolling A back to OVERWRITTEN.
    let sram_path = a.roms.join("gba/Zelda.srm");
    a.store
        .run_local_restore(
            &[sram_path.as_path()],
            || "conflict".to_string(),
            |e| e,
            || false,
            |commit| {
                std::fs::write(&sram_path, b"OLD-GOOD").unwrap();
                commit()?;
                Ok::<(), String>(())
            },
        )
        .unwrap();
    let r = a.sync(&b).unwrap();
    assert_eq!(r.sent, ["gba/Zelda.srm"], "restored save pushes forward to peer instead of being reverted");
    assert!(r.asked.is_empty());
    assert_eq!(b.read("gba/Zelda.srm").as_deref(), Some(&b"OLD-GOOD"[..]));

    // Open conflict blocks run_local_restore cleanly.
    a.write("gba/Zelda.srm", b"A-BRANCH");
    b.write("gba/Zelda.srm", b"B-BRANCH");
    assert_eq!(a.sync(&b).unwrap().asked, ["gba/Zelda.srm"]);
    let blocked = a
        .store
        .run_local_restore(&[sram_path.as_path()], || "open-conflict".to_string(), |e| e, || false, |_| Ok::<(), String>(()));
    assert_eq!(blocked, Err("open-conflict".to_string()));
}

#[test]
fn partial_local_restore_blocks_pocket_sync_until_recovery_clears_journal() {
    let a = Pocket::new("partial-a");
    let b = Pocket::new("partial-b");
    a.pair_with(&b);
    a.write("gba/Zelda.gba", b"rom");
    b.write("gba/Zelda.gba", b"rom");
    a.write("gba/Zelda.srm", b"CURRENT");
    assert_eq!(a.sync(&b).unwrap().sent, ["gba/Zelda.srm"]);

    // Simulate a partial restore that wrote new bytes on disk and left a pending journal.
    let sram_path = a.roms.join("gba/Zelda.srm");
    let err = a.store.run_local_restore(
        &[sram_path.as_path()],
        || "conflict".to_string(),
        |e| e,
        || true,
        |_| {
            std::fs::write(&sram_path, b"HALF-RESTORED").unwrap();
            Err::<(), String>("rtc rename failed".into())
        },
    );
    assert!(err.is_err());

    // While the journal is pending, both outgoing and incoming Pocket Sync are blocked as Busy,
    // and Store::replace itself refuses overwrites under the lock so an in-flight pull cannot
    // overwrite half-restored files before journal replay.
    assert!(matches!(a.sync(&b), Err(SyncError::Busy)));
    assert!(matches!(b.sync(&a), Err(SyncError::Busy)));
    assert!(a.store.replace("gba/Zelda.srm", b"FROM-PULL", 100).is_err());
    assert_eq!(a.read("gba/Zelda.srm").as_deref(), Some(&b"HALF-RESTORED"[..]));
    assert_eq!(b.read("gba/Zelda.srm").as_deref(), Some(&b"CURRENT"[..]));

    // Once recovery finishes and clears the journal, sync resumes and pushes the recovered save.
    a.store
        .run_local_restore(
            &[sram_path.as_path()],
            || "conflict".to_string(),
            |e| e,
            || false,
            |commit| {
                std::fs::write(&sram_path, b"RECOVERED").unwrap();
                commit()?;
                Ok::<(), String>(())
            },
        )
        .unwrap();
    let r = a.sync(&b).unwrap();
    assert_eq!(r.sent, ["gba/Zelda.srm"]);
    assert_eq!(b.read("gba/Zelda.srm").as_deref(), Some(&b"RECOVERED"[..]));

    // Stopping Pocket Sync immediately blocks lingering workers (`set_stopped(true)`), and
    // `run_under_lock` still records a pending journal so re-enabling stays blocked until recovery.
    a.store.set_stopped(true);
    assert!(matches!(a.sync(&b), Err(SyncError::Busy)));
    assert!(a.store.replace("gba/Zelda.srm", b"STRAY", 100).is_err());
    let _ = a.store.run_under_lock(|| true, || Err::<(), &str>("partial"));
    a.store.set_stopped(false);
    assert!(matches!(a.sync(&b), Err(SyncError::Busy)), "pending journal keeps sync blocked after restart");
    a.store.run_under_lock(|| false, || Ok::<(), &str>(())).unwrap();
    assert!(a.sync(&b).is_ok());
}

#[test]
fn restoring_back_to_previously_synced_bytes_never_lets_peer_silently_overwrite() {
    let a = Pocket::new("restore-vv-a");
    let b = Pocket::new("restore-vv-b");
    a.pair_with(&b);
    a.write("gba/Zelda.gba", b"rom");
    b.write("gba/Zelda.gba", b"rom");
    // Both devices sync version A.
    a.write("gba/Zelda.srm", b"VERSION-A");
    assert_eq!(a.sync(&b).unwrap().sent, ["gba/Zelda.srm"]);

    // Local device plays to B (not yet bookkept in versions.json), peer plays to C.
    a.write("gba/Zelda.srm", b"VERSION-B");
    b.write("gba/Zelda.srm", b"VERSION-C");

    // Capture a planned step BEFORE the restore (simulating an in-flight sync that saw A on A
    // and C on B and planned to Pull C over A / Push C over A with `expect = sha(A)`).
    let b_entries = b.store.index();
    let b_entry_c = b_entries.into_iter().find(|e| e.rel == "gba/Zelda.srm").unwrap();
    let a_sha = sha256_hex(b"VERSION-A");
    let a_vv_before = a.store.versions(|vs| vs.0.get("gba/Zelda.srm").unwrap().vv.clone()).unwrap();
    let stale_local = Entry {
        rel: "gba/Zelda.srm".into(),
        system: "gba".into(),
        stem: "Zelda".into(),
        ext: "srm".into(),
        crc: None,
        size: b"VERSION-A".len() as u64,
        mtime: 0,
        sha: a_sha.clone(),
        vv: a_vv_before,
        asking: None,
        marks: Vec::new(),
        open_copy: false,
    };

    // Local device restores back from B to A: version vector MUST advance BEFORE journal removal
    // even though A's hash equals the last recorded hash in versions.json.
    let sram_path = a.roms.join("gba/Zelda.srm");
    let hist = a.roms.join("backup/pocket-ui-history");
    let states = a.roms.join("savestates");
    let lim = crate::save_history::Limits { min_free_bytes: 0, ..Default::default() };
    let crate::save_history::CaptureOutcome::Saved(entry_a) = crate::save_history::capture(
        &hist,
        &a.roms,
        &sram_path,
        b"VERSION-A",
        None,
        None,
        crate::save_history::Reason::BeforeOverwrite,
        1000,
        lim,
    )
    .unwrap() else {
        panic!();
    };
    a.store
        .run_local_restore(
            &[sram_path.as_path()],
            || crate::save_history::RestoreError::OpenConflict,
            crate::save_history::RestoreError::PartialCommit,
            || crate::save_history::pending_restore_paths(&hist).map_or(true, |p| p.is_some()),
            |commit| {
                // Verify the journal is STILL on disk when `commit()` saves `versions.json`.
                let mut wrapped = || {
                    assert!(hist.join(crate::save_history::RESTORE_TX).is_file(), "journal must remain on disk until versions.json is durable");
                    commit()
                };
                crate::save_history::restore_battery_with_hook(
                    &hist,
                    &a.roms,
                    &states,
                    "gba",
                    "Zelda",
                    &sram_path,
                    None,
                    &entry_a.id,
                    2000,
                    lim,
                    &mut wrapped,
                )
            },
        )
        .unwrap();
    assert!(!hist.join(crate::save_history::RESTORE_TX).exists());

    // 1. An in-flight Push (`put_one`) from peer B expecting `sha(A)` MUST return 409 because A's
    //    recorded vector advanced past B's planned vector!
    let put_res = a.store.versions(|vs| put_one(&a.store, vs, &mut CrcCache::default(), &b_entry_c, "gba/Zelda.srm", &a_sha, b"VERSION-C", false, false)).unwrap();
    assert_eq!(put_res.map_err(|(st, _)| st), Err(409), "in-flight push must not overwrite restored A");
    assert_eq!(a.read("gba/Zelda.srm").as_deref(), Some(&b"VERSION-A"[..]));

    // 2. An in-flight Pull (`apply(Action::Pull)` / `pull_many`) planned before the restore MUST
    //    also fail instead of overwriting restored A!
    let peer_b = a.peer(&b);
    let conn = Conn { peer: &peer_b, me: &a.store.me.id };
    let stale_step = super::super::Step {
        local: Some(stale_local),
        remote: Some(b_entry_c.clone()),
        action: Action::Pull,
    };
    assert!(apply(&a.store, &conn, &stale_step).is_err(), "in-flight single pull must not overwrite restored A");
    assert_eq!(a.read("gba/Zelda.srm").as_deref(), Some(&b"VERSION-A"[..]));
    let mut rep = Report::default();
    pull_many(&a.store, &conn, &[stale_step], &mut rep, &|| false).unwrap();
    assert!(rep.fetched.is_empty() && rep.failed == ["gba/Zelda.srm"], "in-flight batch pull must not overwrite restored A: {rep:?}");
    assert_eq!(a.read("gba/Zelda.srm").as_deref(), Some(&b"VERSION-A"[..]));

    // 3. Normal subsequent sync sees concurrent vectors and raises Two versions (never silent overwrite).
    let r = a.sync(&b).unwrap();
    assert!(r.fetched.is_empty(), "peer's C must NOT silently overwrite restored A: {r:?}");
    assert_eq!(r.asked, ["gba/Zelda.srm"], "must ask in Two versions instead of overwriting A");
    assert_eq!(a.read("gba/Zelda.srm").as_deref(), Some(&b"VERSION-A"[..]));
}

#[test]
fn local_restore_propagates_save_read_error_and_keeps_journal() {
    let a = Pocket::new("a-read-err");
    a.write("gba/Zelda.srm", b"VERSION-A");
    let before = a.store.index();
    let before_vv = before[0].vv.clone();

    let sram_path = a.roms.join("gba/Zelda.srm");
    let hist = a.roms.join("backup/pocket-ui-history");
    std::fs::create_dir_all(&hist).unwrap();
    let tx_path = hist.join(crate::save_history::RESTORE_TX);
    std::fs::write(&tx_path, b"pending").unwrap();

    // If hashing the restored save fails (here `std::fs::read` returns EISDIR/ENOENT),
    // `commit()` MUST fail so the restore keeps its journal on disk and blocks sync for retry.
    std::fs::remove_file(&sram_path).unwrap();
    std::fs::create_dir(&sram_path).unwrap();
    let err = a
        .store
        .run_local_restore(
            &[sram_path.as_path()],
            || "open-conflict".to_string(),
            |e| e,
            || tx_path.exists(),
            |commit| -> Result<(), String> {
                commit()?;
                std::fs::remove_file(&tx_path).map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .unwrap_err();
    assert!(err.contains("could not read restored save"), "expected read error, got: {err}");
    assert!(tx_path.exists(), "journal must stay on disk when bookkeeping cannot hash the save");
    assert!(a.store.sync_blocked(), "sync must remain blocked while journal is pending");

    // Once the save file is readable again, replay commits the bumped vector and clears the journal.
    std::fs::remove_dir(&sram_path).unwrap();
    a.write("gba/Zelda.srm", b"VERSION-A");
    a.store
        .run_local_restore(
            &[sram_path.as_path()],
            || "open-conflict".to_string(),
            |e| e,
            || tx_path.exists(),
            |commit| -> Result<(), String> {
                commit()?;
                std::fs::remove_file(&tx_path).map_err(|e| e.to_string())?;
                Ok(())
            },
        )
        .unwrap();
    assert!(!tx_path.exists());
    assert!(!a.store.sync_blocked());
    let after = a.store.index();
    assert_ne!(after[0].vv, before_vv, "version vector must advance on retry even for identical bytes");
}

#[test]
fn legacy_v2_rtc_remove_journal_clears_rtc_and_blocks_stale_peer_resurrection() {
    let a = Pocket::new("a-rtc-rm");
    let b = Pocket::new("b-rtc-rm");
    a.pair_with(&b);
    a.write("gba/Pokemon.srm", b"VERSION-A");
    a.write("gba/Pokemon.rtc", b"STALE-RTC");
    a.sync(&b).unwrap();
    assert_eq!(b.read("gba/Pokemon.rtc").as_deref(), Some(&b"STALE-RTC"[..]));
    let before = a.store.index();
    let before_srm_vv = before.iter().find(|e| e.rel == "gba/Pokemon.srm").unwrap().vv.clone();

    let sram_path = a.roms.join("gba/Pokemon.srm");
    let rtc_path = a.roms.join("gba/Pokemon.rtc");
    let staged_sram = a.roms.join("gba/.Pokemon.srm.restore-tmp-1");
    std::fs::write(&staged_sram, b"VERSION-A").unwrap();
    let hist = a.roms.join("backup/pocket-ui-history");
    let states = a.roms.join("savestates");
    std::fs::create_dir_all(&hist).unwrap();
    std::fs::create_dir_all(&states).unwrap();

    // Hand-craft a legacy v2 restore journal with `rtc_remove` (as written prior to 0-byte RTC staging).
    let tx_json = serde_json::json!({
        "version": 2,
        "now": 2000,
        "sram": { "from": staged_sram, "to": sram_path },
        "sram_sha256": sha256_hex(b"VERSION-A"),
        "rtc": null,
        "rtc_sha256": null,
        "rtc_remove": rtc_path,
        "park_auto": []
    });
    let tx_path = hist.join(crate::save_history::RESTORE_TX);
    std::fs::write(&tx_path, serde_json::to_vec(&tx_json).unwrap()).unwrap();

    let pending = crate::save_history::pending_restore_paths(&hist).unwrap().unwrap();
    assert_eq!(pending, vec![sram_path.clone(), rtc_path.clone()]);
    let refs: Vec<&Path> = pending.iter().map(PathBuf::as_path).collect();

    // Recovery replaces `rtc_remove` with a versioned 0-byte cleared `.rtc` and advances both
    // SRAM's and RTC's version vectors under strict bookkeeping.
    let replayed = a
        .store
        .run_local_restore(
            &refs,
            || "open-conflict".to_string(),
            |e| e,
            || crate::save_history::pending_restore_paths(&hist).map_or(true, |p| p.is_some()),
            |commit| crate::save_history::recover_pending_restore_with_hook(&hist, &a.roms, &states, commit),
        )
        .unwrap();
    assert!(replayed);
    assert!(!tx_path.exists());
    assert_eq!(a.read("gba/Pokemon.srm").as_deref(), Some(&b"VERSION-A"[..]));
    assert_eq!(a.read("gba/Pokemon.rtc").as_deref(), Some(&b""[..]), "legacy rtc_remove must write a 0-byte cleared RTC");
    assert!(!a.store.sync_blocked());
    let after = a.store.index();
    let after_srm_vv = after.iter().find(|e| e.rel == "gba/Pokemon.srm").unwrap().vv.clone();
    assert_ne!(after_srm_vv, before_srm_vv, "SRAM version vector must advance even when bytes match");

    // Syncing against peer B (which still holds `STALE-RTC`) MUST push the 0-byte cleared `.rtc`
    // forward and NEVER silently pull B's stale `.rtc` back onto A!
    let r = a.sync(&b).unwrap();
    assert!(r.fetched.is_empty(), "peer's stale RTC must not be pulled back: {r:?}");
    assert_eq!(a.read("gba/Pokemon.rtc").as_deref(), Some(&b""[..]));
    assert_eq!(b.read("gba/Pokemon.rtc").as_deref(), Some(&b""[..]));
}

#[test]
fn hardened_crc_swap_cannot_redirect_a_first_save_or_overwrite_by_name() {
    for android in [false, true] {
        for pull in [false, true] {
            let (a, b) = (Pocket::new("sender"), Pocket::made("receiver", android));
            paired(&a, &b);
            a.write("gb/A.gb", b"AAA");
            a.write("gb/A.srm", b"new save");
            b.write("gb/B.gb", b"AAA");
            let game = b.roms.join("gb/B.gb");
            let time = game.metadata().unwrap().modified().unwrap();
            let mut crcs = b.store.crcs();
            assert_eq!(crcs.crc(&game), Some(crc32fast::hash(b"AAA")));
            b.store.keep_crcs(&crcs);
            b.write("gb/B.gb", b"BBB");
            std::fs::File::options().write(true).open(&game).unwrap().set_modified(time).unwrap();
            b.write("gb/C.gb", b"AAA");
            let report = if pull { b.sync(&a).unwrap() } else { a.sync(&b).unwrap() };
            assert_eq!(b.read("gb/C.srm").as_deref(), Some(&b"new save"[..]), "android={android} pull={pull} {report:?}");
            assert!(b.read("gb/B.srm").is_none());
            let e = a.store.index().remove(0);
            b.write("gb/B.srm", b"keep");
            let old = sha256_hex(b"keep");
            let result = b.store.versions(|v| put_one(&b.store, v, &mut crcs, &e, "gb/B.srm", &old, b"new save", false, false)).unwrap();
            assert!(result.is_err());
            assert_eq!(b.read("gb/B.srm").unwrap(), b"keep");
        }
    }
}

#[test]
fn hardened_crc_equal_sized_updates_survive_in_either_order() {
    let a = Pocket::new("updates");
    let (mut x, mut y) = (a.store.crcs(), a.store.crcs());
    a.write("gb/A.gb", b"AAA");
    a.write("gb/B.gb", b"BBB");
    x.crc(&a.roms.join("gb/A.gb")).unwrap();
    y.crc(&a.roms.join("gb/B.gb")).unwrap();
    a.store.keep_crcs(&x);
    a.store.keep_crcs(&y);
    assert_eq!(a.store.crcs().0.len(), 2);
}

#[test]
fn legacy_plaintext_pair_is_rejected_and_peer_debug_redacts_key() {
    let b = Pocket::new("B");
    let p = Pairing::new().unwrap();
    let code = p.code.clone();
    *b.svc.pairing.lock().unwrap() = Some(p);
    let mut s = TcpStream::connect(b.addr()).unwrap();
    let body = json!({"id": "ATTACKER01", "name": "Evil", "code": code, "port": 1234}).to_string();
    write!(
        s,
        "POST /pair HTTP/1.1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).unwrap();
    assert!(resp.starts_with("HTTP/1.1 426 "), "legacy /pair must be rejected: {resp}");
    assert!(b.svc.peers.lock().unwrap().0.is_empty());

    let peer = Peer { id: "ID1".into(), name: "P".into(), addr: "127.0.0.1:1".into(), key: [0xab; 32], proto: PROTO_VERSION };
    let dbg = format!("{peer:?}");
    assert!(!dbg.contains("171") && !dbg.contains("abab"), "Peer Debug must redact key: {dbg}");
}

#[test]
fn server_rejects_oversized_headers_ambiguous_framing_and_unauth_large_body() {
    let b = Pocket::new("B-guard");
    // 1. Oversized header (> 16 KiB without CRLF) -> 431.
    let mut s = TcpStream::connect(b.addr()).unwrap();
    let big_line = format!("GET /index HTTP/1.1\r\nX-Pad: {}\r\n\r\n", "a".repeat(20 * 1024));
    let _ = s.write_all(big_line.as_bytes());
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    assert!(resp.starts_with("HTTP/1.1 431 "), "oversized header must return 431: {resp}");

    // 2. Duplicate Content-Length -> 400.
    let mut s = TcpStream::connect(b.addr()).unwrap();
    let _ = s.write_all(b"POST /pair/v2/init HTTP/1.1\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}");
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    assert!(resp.starts_with("HTTP/1.1 400 "), "duplicate Content-Length must return 400: {resp}");

    // 3. Transfer-Encoding -> 400.
    let mut s = TcpStream::connect(b.addr()).unwrap();
    let _ = s.write_all(b"POST /pair/v2/init HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n");
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    assert!(resp.starts_with("HTTP/1.1 400 "), "Transfer-Encoding must return 400: {resp}");

    // 4. Unauthenticated PUT /file claiming huge Content-Length is rejected 401 BEFORE body arrives.
    let mut s = TcpStream::connect(b.addr()).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let _ = s.write_all(
        b"PUT /file?rel=gba/A.srm&vv=X:1&mtime=1&expect=none HTTP/1.1\r\nContent-Length: 10000000\r\nX-Pocket-Proto: 2\r\nX-Pocket-Id: STRANGER\r\nX-Pocket-Nonce: 00000000000000000000000000000001\r\nX-Pocket-Head-Sig: 0000000000000000000000000000000000000000000000000000000000000000\r\n\r\n",
    );
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    assert!(resp.starts_with("HTTP/1.1 401 "), "unauth huge PUT must fail before body read: {resp}");
}

#[cfg(unix)]
#[test]
fn server_refuses_to_overwrite_unreadable_save_and_blocks_orphan_rtc() {
    use std::os::unix::fs::PermissionsExt;
    let (a, b) = (Pocket::new("A-unr"), Pocket::new("B-unr"));
    paired(&a, &b);
    b.write("gba/Emerald.gba", b"emerald rom");
    // 1. Oversize existing save (> MAX_SAVE, sparse so instant & works even as uid 0):
    //    `probe_save` MUST report Unreadable (never Missing), refusing `expect=none` without overwriting!
    let save_path = b.roms.join("gba/Emerald.srm");
    {
        let mut f = std::fs::File::create(&save_path).unwrap();
        f.write_all(b"precious oversize save").unwrap();
        f.set_len(super::super::MAX_SAVE + 1).unwrap();
    }
    let peer = a.peer(&b);
    let c = Conn { peer: &peer, me: &a.store.me.id };
    let target = "/file?rel=gba/Emerald.srm&vv=A:1&mtime=1&expect=none";
    let (st, _, _) = c.call("PUT", target, b"replacement").unwrap();
    assert_eq!(st, 409, "unreadable/oversize existing save must NEVER be overwritten");
    assert_eq!(std::fs::metadata(&save_path).unwrap().len(), super::super::MAX_SAVE + 1);
    let mut head = [0u8; 22];
    std::fs::File::open(&save_path).unwrap().read_exact(&mut head).unwrap();
    assert_eq!(&head, b"precious oversize save");

    // 2. Permission-denied save (when not running as root): also refused with 409 and untouched.
    if unsafe { libc::geteuid() } != 0 {
        b.write("gba/Perm.gba", b"perm rom");
        b.write("gba/Perm.srm", b"precious perm save");
        let perm_path = b.roms.join("gba/Perm.srm");
        std::fs::set_permissions(&perm_path, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (st, _, _) = c.call("PUT", "/file?rel=gba/Perm.srm&vv=A:1&mtime=1&expect=none", b"replacement").unwrap();
        assert_eq!(st, 409, "chmod 000 existing save must NEVER be overwritten");
        std::fs::set_permissions(&perm_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(b.read("gba/Perm.srm").as_deref(), Some(&b"precious perm save"[..]));
    }

    // 3. Symlink at save path: refused (never replaced, target untouched).
    let outside = b._dir.join("outside.txt");
    std::fs::write(&outside, b"outside data").unwrap();
    b.write("gba/Link.gba", b"link rom");
    std::os::unix::fs::symlink(&outside, b.roms.join("gba/Link.srm")).unwrap();
    let (st, _, _) = c.call("PUT", "/file?rel=gba/Link.srm&vv=A:1&mtime=1&expect=none", b"replacement").unwrap();
    assert_eq!(st, 409, "symlinked save must NEVER be overwritten");
    assert_eq!(std::fs::read(&outside).unwrap(), b"outside data");

    // 4. Orphan `.rtc` on server (no `.srm` yet): PUT with `no_rtc=1` MUST refuse with 409.
    b.write("gba/Ruby.gba", b"ruby rom");
    b.write("gba/Ruby.rtc", b"live clock");
    let rtc_target = "/file?rel=gba/Ruby.srm&vv=A:1&mtime=1&expect=none&no_rtc=1&require_rom=1";
    let (st, _, body) = c.call("PUT", rtc_target, b"sram without rtc").unwrap();
    assert_eq!(st, 409, "orphan .rtc must block SRAM-only push");
    assert_eq!(body, b"clock sidecar present");
    assert!(b.read("gba/Ruby.srm").is_none());
}

#[test]
fn server_rejects_replayed_mutating_request() {
    let (a, b) = (Pocket::new("A-rep"), Pocket::new("B-rep"));
    paired(&a, &b);
    b.write("gba/Game.gba", b"rom");
    let peer = a.peer(&b);
    let c = Conn { peer: &peer, me: &a.store.me.id };
    let (st, h, _) = c.call_raw("GET", "/challenge", b"", "").unwrap();
    assert_eq!(st, 200);
    let ch = h.get("x-pocket-challenge").unwrap().clone();

    let target = "/file?rel=gba/Game.srm&vv=A:1&mtime=1&expect=none";
    let cnonce = "11223344556677889900aabbccddeeff";
    let (ct, head_sig) = seal_req_v2(&peer.key, &a.store.me.id, &peer.id, "PUT", target, cnonce, &ch, b"v1");
    let send_once = || {
        let mut s = TcpStream::connect(b.addr()).unwrap();
        write_msg(
            &mut s,
            &format!("PUT {target} HTTP/1.1"),
            &[
                ("X-Pocket-Proto", PROTO_V2.to_string()),
                ("X-Pocket-Id", a.store.me.id.clone()),
                ("X-Pocket-To", peer.id.clone()),
                ("X-Pocket-Nonce", cnonce.to_string()),
                ("X-Pocket-Challenge", ch.clone()),
                ("X-Pocket-Head-Sig", head_sig.clone()),
            ],
            &ct,
        )
        .unwrap();
        let mut resp = Vec::new();
        let _ = s.read_to_end(&mut resp);
        String::from_utf8_lossy(&resp).lines().next().unwrap_or("").to_string()
    };
    assert!(send_once().starts_with("HTTP/1.1 200 "));
    assert!(send_once().starts_with("HTTP/1.1 409 "), "replayed PUT with same challenge/nonce must be rejected");
}

#[test]
fn discovery_announces_proto_v2_and_incompatible_peers_report_upgrade_needed() {
    // 1. Live v2 responder advertises both `"pocket-sync": 2` and `"proto": 2`.
    let b = Pocket::new("B-disc");
    *b.svc.pairing.lock().unwrap() = Some(Pairing::new().unwrap());
    let u = UdpSocket::bind("127.0.0.1:0").unwrap();
    let uaddr = u.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (s2, st2) = (b.svc.clone(), stop.clone());
    let h = std::thread::spawn(move || answer_discovery(u, s2, st2));

    // Check raw UDP JSON payload directly.
    let probe = UdpSocket::bind("127.0.0.1:0").unwrap();
    probe.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    probe.send_to(DISCOVERY_ASK, uaddr).unwrap();
    let mut raw = [0u8; 512];
    let n = probe.recv(&mut raw).unwrap();
    let v: Value = serde_json::from_slice(&raw[..n]).unwrap();
    assert_eq!(v["pocket-sync"].as_u64(), Some(PROTO_VERSION as u64));
    assert_eq!(v["proto"].as_u64(), Some(PROTO_VERSION as u64));

    // 2. Simulated legacy v1 responder (`"pocket-sync": 1`, no `"proto"`) and future v3 responder.
    let u_old = UdpSocket::bind("127.0.0.1:0").unwrap();
    let old_addr = u_old.local_addr().unwrap();
    let u_fut = UdpSocket::bind("127.0.0.1:0").unwrap();
    let fut_addr = u_fut.local_addr().unwrap();
    let t_old = std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        if let Ok((_, from)) = u_old.recv_from(&mut buf) {
            let reply = json!({"pocket-sync": 1, "id": "OLDPEER1", "name": "Old Brick", "port": 47811, "pairing": true});
            let _ = u_old.send_to(reply.to_string().as_bytes(), from);
        }
    });
    let t_fut = std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        if let Ok((_, from)) = u_fut.recv_from(&mut buf) {
            let reply = json!({"pocket-sync": 3, "proto": 3, "id": "FUTPEER3", "name": "Future Pocket", "port": 47811, "pairing": true});
            let _ = u_fut.send_to(reply.to_string().as_bytes(), from);
        }
    });

    let found = discover_at(&[uaddr, old_addr, fut_addr], Duration::from_millis(400));
    stop.store(true, Ordering::Relaxed);
    let _ = h.join();
    let _ = t_old.join();
    let _ = t_fut.join();

    let cur = found.iter().find(|f| f.id == b.store.me.id).expect("v2 peer discovered");
    assert_eq!(cur.proto, PROTO_VERSION);
    assert!(cur.compatible());
    let old = found.iter().find(|f| f.id == "OLDPEER1").expect("legacy v1 peer discovered");
    assert_eq!(old.proto, 1);
    assert!(!old.compatible());
    let fut = found.iter().find(|f| f.id == "FUTPEER3").expect("future v3 peer discovered");
    assert_eq!(fut.proto, 3);
    assert!(!fut.compatible());

    // 3. Pairing and syncing against a legacy v1 server (bare 401 without X-Pocket-Proto) or a 426 server
    //    must report `SyncError::Incompatible` and log `Last::Incompatible`.
    let a = Pocket::new("A-compat");
    for raw_reply in [
        "HTTP/1.1 401 Unpaired\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 426 Upgrade\r\nX-Pocket-Proto: 2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ] {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let reply = raw_reply.to_string();
        let srv = std::thread::spawn(move || {
            for _ in 0..2 {
                if let Ok((mut c, _)) = l.accept() {
                    let mut buf = [0u8; 2048];
                    let _ = c.read(&mut buf);
                    let _ = c.write_all(reply.as_bytes());
                }
            }
        });
        let mut peers = Peers::default();
        assert_eq!(pair(&a.store, &mut peers, addr, "123456", a.port), Err(SyncError::Incompatible));
        let p = Peer { id: "OLD1".into(), name: "Old".into(), addr: addr.to_string(), key: [7; 32], proto: PROTO_VERSION };
        assert_eq!(sync_with(&a.store, &p, &|| false), Err(SyncError::Incompatible));
        assert_eq!(crate::pocket_sync::log::Log::load(&a.store.dir).state("OLD1").last, crate::pocket_sync::log::Last::Incompatible);
        let _ = srv.join();
    }
}

#[test]
fn put_many_and_get_many_transfer_valid_saves_up_to_max_save() {
    let (a, b, c) = (Pocket::new("A-big"), Pocket::new("B-big"), Pocket::new("C-big"));
    paired(&a, &b);
    paired(&b, &c);
    a.write("nds/Huge.nds", b"rom");
    b.write("nds/Huge.nds", b"rom");
    c.write("nds/Huge.nds", b"rom");

    // 10 MiB save (larger than BATCH_BYTES = 8 MiB, previously aborted /put-many with 413!)
    // plus a full MAX_SAVE (16 MiB) save.
    for size in [10 * 1024 * 1024usize, super::super::MAX_SAVE as usize] {
        let mut big = vec![0u8; size];
        for (i, byte) in big.iter_mut().enumerate().take(4096) {
            *byte = (i as u8).wrapping_mul(31).wrapping_add((size >> 20) as u8);
        }
        big[size - 1] = 0x5a;
        a.write("nds/Huge.sav", &big);

        let r_push = a.sync(&b).unwrap();
        assert_eq!(r_push.sent, vec!["nds/Huge.sav"], "push of {size} B save must succeed");
        assert!(r_push.failed.is_empty(), "{r_push:?}");
        assert_eq!(b.read("nds/Huge.sav").as_deref(), Some(big.as_slice()));

        let r_pull = c.sync(&b).unwrap();
        assert_eq!(r_pull.fetched, vec!["nds/Huge.sav"], "pull of {size} B save must succeed");
        assert!(r_pull.failed.is_empty(), "{r_pull:?}");
        assert_eq!(c.read("nds/Huge.sav").as_deref(), Some(big.as_slice()));
    }
}

#[test]
fn legacy_v1_peer_keys_require_repair_without_deleting_data() {
    let (a, b) = (Pocket::new("A-v1"), Pocket::new("B-v1"));
    a.write("gba/Emerald.gba", b"rom");
    b.write("gba/Emerald.gba", b"rom");
    a.write("gba/Emerald.srm", b"precious-save");

    // Write legacy v1 peers.json (no "v" field) on both A and B.
    let key = [0x33u8; 32];
    let write_legacy = |dir: &Path, id: &str, name: &str, addr: SocketAddr| {
        std::fs::create_dir_all(dir).unwrap();
        let raw = json!({"peers": [{"id": id, "name": name, "addr": addr.to_string(), "key": hex(&key)}]});
        std::fs::write(dir.join("peers.json"), raw.to_string()).unwrap();
    };
    write_legacy(&a.store.dir, &b.store.me.id, "B-v1", b.addr());
    write_legacy(&b.store.dir, &a.store.me.id, "A-v1", a.addr());

    // 1. Legacy entries load with proto=1 (!is_v2()) and files on disk stay untouched.
    let loaded_a = Peers::load(&a.store.dir);
    assert_eq!(loaded_a.0.len(), 1);
    assert_eq!(loaded_a.0[0].proto, 1);
    assert!(!loaded_a.0[0].is_v2());

    // 2. Client sync_with refuses legacy v1 peer locally as Unpaired and keeps peers.json & saves intact.
    assert_eq!(sync_with(&a.store, &loaded_a.0[0], &|| false), Err(SyncError::Unpaired));
    assert_eq!(crate::pocket_sync::log::Log::load(&a.store.dir).state(&b.store.me.id).last, crate::pocket_sync::log::Last::Unpaired);
    assert!(a.store.dir.join("peers.json").exists(), "peers.json must not be deleted");
    assert_eq!(a.read("gba/Emerald.srm").as_deref(), Some(&b"precious-save"[..]));

    // 3. Even if a client claims proto=2 with the old v1 key, server B rejects its own legacy v1 entry
    //    with 401 + X-Pocket-Proto: 2 -> SyncError::Unpaired (NOT Incompatible, and NOT synced!).
    let mut forged_v2 = loaded_a.0[0].clone();
    forged_v2.proto = PROTO_VERSION;
    assert_eq!(sync_with(&a.store, &forged_v2, &|| false), Err(SyncError::Unpaired));
    assert!(b.read("gba/Emerald.srm").is_none(), "legacy key must never authenticate on server");

    // 4. Re-pairing via CPace v2 upgrades peers.json to "v": 2 and restores sync cleanly.
    a.pair_with(&b);
    let upgraded = Peers::load(&a.store.dir);
    assert_eq!(upgraded.0[0].proto, PROTO_VERSION);
    assert!(upgraded.0[0].is_v2());
    let rep = a.sync(&b).unwrap();
    assert_eq!(rep.sent, vec!["gba/Emerald.srm"]);
    assert_eq!(b.read("gba/Emerald.srm").as_deref(), Some(&b"precious-save"[..]));
}

#[test]
fn android_and_linux_v2_conflict_survives_mixed_version_refusals_and_resolves_cleanly() {
    let (linux, android) = (Pocket::new("Linux-v2"), Pocket::android("Android-v2"));
    paired(&linux, &android);
    linux.write("gba/Metroid.gba", b"metroid rom");
    android.write("GBA/Metroid Fusion.gba", b"metroid rom");
    linux.write("gba/Metroid.srm", b"common-base");
    let r = linux.sync(&android).unwrap();
    assert_eq!(r.sent, ["gba/Metroid.srm"]);
    assert_eq!(android.read("GBA/Metroid Fusion.srm").as_deref(), Some(&b"common-base"[..]));

    // Both sides advance independently to create an open Two versions conflict.
    linux.write("gba/Metroid.srm", b"linux-branch");
    android.write("GBA/Metroid Fusion.srm", b"android-branch");
    let r = android.sync(&linux).unwrap();
    assert_eq!(r.asked, ["GBA/Metroid Fusion.srm"]);
    assert_eq!(android.store.copies("GBA/Metroid Fusion.srm").len(), 1);
    let asking_before = android.store.index().into_iter().find(|e| e.rel == "GBA/Metroid Fusion.srm").unwrap().asking;
    assert!(asking_before.is_some());

    // A legacy v1 peer entry and an incompatible v1 server must both refuse cleanly without clearing
    // the open conflict copy or modifying either side's save.
    let legacy_peer = Peer {
        id: "OLDV1".into(),
        name: "Legacy v1".into(),
        addr: linux.addr().to_string(),
        key: [0x44; 32],
        proto: 1,
    };
    assert_eq!(sync_with(&android.store, &legacy_peer, &|| false), Err(SyncError::Unpaired));

    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let old_addr = l.local_addr().unwrap();
    let srv = std::thread::spawn(move || {
        if let Ok((mut c, _)) = l.accept() {
            let mut buf = [0u8; 2048];
            let _ = c.read(&mut buf);
            let _ = c.write_all(b"HTTP/1.1 401 Unpaired\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let incompat_peer = Peer {
        id: "OLDSRV".into(),
        name: "Old Server".into(),
        addr: old_addr.to_string(),
        key: [0x55; 32],
        proto: PROTO_VERSION,
    };
    assert_eq!(sync_with(&android.store, &incompat_peer, &|| false), Err(SyncError::Incompatible));
    let _ = srv.join();

    // Open conflict and both saves are untouched after mixed-version refusals.
    assert_eq!(android.read("GBA/Metroid Fusion.srm").as_deref(), Some(&b"android-branch"[..]));
    assert_eq!(linux.read("gba/Metroid.srm").as_deref(), Some(&b"linux-branch"[..]));
    assert_eq!(android.store.copies("GBA/Metroid Fusion.srm").len(), 1);
    assert_eq!(
        android.store.index().into_iter().find(|e| e.rel == "GBA/Metroid Fusion.srm").unwrap().asking,
        asking_before
    );

    // Resolving the conflict on Android propagates cleanly to Linux over v2 with a verified backup.
    android.choose_copy("GBA/Metroid Fusion.srm");
    let r = android.sync(&linux).unwrap();
    assert!(r.asked.is_empty() && r.failed.is_empty(), "{r:?}");
    assert_eq!(android.read("GBA/Metroid Fusion.srm").as_deref(), Some(&b"linux-branch"[..]));
    assert_eq!(linux.read("gba/Metroid.srm").as_deref(), Some(&b"linux-branch"[..]));
    assert!(android.store.copies("GBA/Metroid Fusion.srm").is_empty());
}

/// A game that plays, or an import that isn't done with it, has its save for itself: nothing comes in and nothing is put aside,
/// and the next sync brings it.
#[test]
fn a_save_from_another_pocket_waits_for_the_games_lock() {
    use crate::moments::tests::locks::waits;
    let (a, b) = (Pocket::android("lock-a"), Pocket::android("lock-b"));
    for p in [&a, &b] {
        p.write("gba/Golden Sun.gba", b"rom of golden sun");
    }
    paired(&a, &b);
    a.write("gba/Golden Sun.srm", b"played on a");
    let key = std::fs::read_dir(b.dir_saves()).ok().and_then(|mut d| d.next()).map(|e| e.unwrap().path());
    let at = key.unwrap_or_else(|| b.store.layout.file("gba/Golden Sun.srm").unwrap().parent().unwrap().to_path_buf());
    let files = b.dir_saves().parent().unwrap().to_path_buf();
    let base = files.join("states").join(at.file_name().unwrap()).join("Golden Sun");
    // The other Pocket brings it, then this one fetches it.
    waits("Pocket Sync", &files, &base, &[&files.join("saves"), &files.join("sync-backups")], &mut || {
        let _ = a.sync(&b);
        let _ = b.sync(&a);
        b.read("gba/Golden Sun.srm").as_deref() == Some(b"played on a")
    });
}
