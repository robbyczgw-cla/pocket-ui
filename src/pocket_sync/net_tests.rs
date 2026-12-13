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
    a.store.set_owned_elsewhere(["gba/golden sun".to_string()].into_iter().collect());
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
    a.store.set_owned_elsewhere(["gba/golden sun".to_string()].into_iter().collect());
    let file = a.roms.join("gba/Golden Sun.srm");
    let r: Result<(), String> = a.store.run_local_restore(&[file.as_path()], || "conflict".to_string(), |e| e, || false, |commit| commit());
    assert_eq!(r, Ok(()));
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
    let put_res = a.store.versions(|vs| put_one(&a.store, vs, &mut CrcCache::default(), &b_entry_c, "gba/Zelda.srm", &a_sha, b"VERSION-C")).unwrap();
    assert_eq!(put_res, Err(409), "in-flight push must not overwrite restored A");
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
            let result = b.store.versions(|v| put_one(&b.store, v, &mut crcs, &e, "gb/B.srm", &old, b"new save")).unwrap();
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
