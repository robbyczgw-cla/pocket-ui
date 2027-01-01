//! Pocket Sync on the mini against pocket-ui's own service (`pocket_ui::pocket_sync::net::serve`) on 127.0.0.1: the
//! same code a pocket-ui OS or Android handheld runs, so pairing, encryption, replay protection, RTC locking,
//! crash recovery, plan and record are checked end to end.
//! A proxy captures or cuts answers in the middle, and hand-made servers test hostile responses and framing.

use super::*;
use pocket_ui::pocket_sync::crypto::{
    open_req_v2, open_resp_v2, seal_req_v2, seal_resp_v2, sign_req_head_v2, sign_resp_head_v2, PROTO_V2,
};
use pocket_ui::pocket_sync::net::{serve, Pairing, Service, Store};
use pocket_ui::pocket_sync::Layout;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("mini-pocket-sync-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The game both handhelds have: the same cartridge bytes (the same CRC), another name there.
const ROM: &[u8] = b"pretend cartridge: the same bytes on both handhelds";

/// A pocket-ui handheld (pocket-ui OS layout: saves beside the games) with its service on a free port.
struct Full {
    root: PathBuf,
    roms: PathBuf,
    svc: Arc<Service>,
    stop: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    addr: SocketAddr,
}

impl Full {
    fn start(name: &str) -> Full {
        // The service takes a game's lock in pocket-ui's own folder. The default one is a handheld's, and nobody may write to it
        // on a computer.
        static DATA: std::sync::Once = std::sync::Once::new();
        DATA.call_once(|| std::env::set_var("POCKETUI_DATA", tmp("pocket-ui-data")));
        let root = tmp(&format!("{name}-full"));
        let roms = root.join("roms");
        std::fs::create_dir_all(roms.join("gba")).unwrap();
        std::fs::write(roms.join("gba/Emerald.gba"), ROM).unwrap();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let me = Me { id: "BRICK1".into(), name: "TrimUI Brick".into() };
        let store = Arc::new(Store::new(data, Layout::beside(roms.clone()), me));
        let busy = Arc::new(AtomicBool::new(false));
        let b = busy.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let svc = Arc::new(Service::new(store, Box::new(move || b.load(Ordering::Relaxed)), addr.port()));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, t) = (svc.clone(), stop.clone());
        std::thread::spawn(move || serve(listener, s, t));
        Full { root, roms, svc, stop, busy, addr }
    }

    fn show_code(&self) -> String {
        let p = Pairing::new().unwrap();
        let code = p.code.clone();
        *self.svc.pairing.lock().unwrap() = Some(p);
        code
    }

    fn save(&self) -> Option<Vec<u8>> {
        std::fs::read(self.roms.join("gba/Emerald.srm")).ok()
    }

    fn play(&self, bytes: &[u8]) {
        std::fs::write(self.roms.join("gba/Emerald.srm"), bytes).unwrap();
    }

    /// Every file in its backup folder (`<roms>/sync-backups/<date>/...`).
    fn backups(&self) -> Vec<Vec<u8>> {
        files(&self.roms.join("sync-backups")).iter().map(|p| std::fs::read(p).unwrap()).collect()
    }
}

impl Drop for Full {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The mini: an Allium card, the game in `Roms/GBA/`, its save where gpSP keeps it.
struct Mini {
    root: PathBuf,
    sd: PathBuf,
    data: PathBuf,
    game: Game,
    gate: Arc<Gate>,
    me: Me,
}

impl Mini {
    fn new(name: &str) -> Mini {
        let root = tmp(&format!("{name}-mini"));
        let sd = root.join("sd");
        std::fs::create_dir_all(sd.join("Roms/GBA")).unwrap();
        let rom = sd.join("Roms/GBA/Pokemon Emerald (USA).gba");
        std::fs::write(&rom, ROM).unwrap();
        let saves = sd.join("Saves/CurrentProfile/saves/gpSP");
        let game = Game::at(&sd, "gba", &rom, saves.join("Pokemon Emerald (USA).srm"), saves.join("Pokemon Emerald (USA).rtc")).unwrap();
        let data = sd.join(".pocket-mini");
        let me = me(&data).unwrap();
        Mini { root, sd, data, game, gate: Arc::new(Gate::default()), me }
    }

    fn pair(&self, full: &Full) -> Peer {
        let code = full.show_code();
        pair(&self.data, &self.me, full.addr, &code, &Arc::new(AtomicBool::new(false))).unwrap()
    }

    fn ctx<'a>(&'a self, peer: &'a Peer) -> Ctx<'a> {
        Ctx { data: &self.data, me: &self.me, peer, gate: &self.gate, cancel: Arc::new(AtomicBool::new(false)) }
    }

    fn save(&self) -> Option<Vec<u8>> {
        std::fs::read(&self.game.save).ok()
    }

    fn play(&self, bytes: &[u8]) {
        std::fs::create_dir_all(self.game.save.parent().unwrap()).unwrap();
        std::fs::write(&self.game.save, bytes).unwrap();
    }

    fn backups(&self) -> Vec<Vec<u8>> {
        files(&self.game.backups).iter().map(|p| std::fs::read(p).unwrap()).collect()
    }

    /// No file of an atomic write left half done anywhere on the card.
    fn no_temp_files(&self) {
        let left: Vec<PathBuf> = files(&self.sd).into_iter().filter(|p| p.to_string_lossy().contains(".tmp-")).collect();
        assert!(left.is_empty(), "temporary files left: {left:?}");
    }
}

impl Drop for Mini {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn files(d: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(d) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_type().unwrap().is_dir() {
            out.extend(files(&p));
        } else {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn save_bytes(tag: u8) -> Vec<u8> {
    (0..8192u32).map(|i| (i as u8) ^ tag).collect()
}

fn done(r: Result<Look, Fail>) -> Done {
    match r {
        Ok(Look::Done(d)) => d,
        other => panic!("expected a finished sync, got {other:?}"),
    }
}

#[test]
fn pairing_takes_only_the_code_shown_there_and_both_sides_know_each_other() {
    let full = Full::start("pair");
    let mini = Mini::new("pair");
    let shown = full.show_code();
    let wrong = if shown == "000000" { "111111" } else { "000000" };
    let cancel = Arc::new(AtomicBool::new(false));
    assert_eq!(pair(&mini.data, &mini.me, full.addr, wrong, &cancel).map(|_| ()), Err(Fail::WrongCode));
    assert_eq!(paired(&mini.data), None, "a wrong code pairs nothing");
    let peer = mini.pair(&full);
    assert_eq!((peer.id.as_str(), peer.name.as_str()), ("BRICK1", "TrimUI Brick"));
    assert_eq!(paired(&mini.data).map(|p| p.id), Some("BRICK1".into()));
    // The pocket-ui side keeps the mini under its own id and name, with the same key.
    let theirs = full.svc.peers.lock().unwrap().get(&mini.me.id).cloned().expect("the mini is paired there");
    assert_eq!((theirs.name.as_str(), theirs.key), (device_name(), peer.key));
    // One code, one handheld: it is gone there now.
    assert_eq!(pair(&mini.data, &mini.me, full.addr, "123456", &cancel).map(|_| ()), Err(Fail::NoCode));
    forget(&mini.data).unwrap();
    assert_eq!(paired(&mini.data), None);
}

#[test]
fn a_save_goes_there_comes_back_played_on_and_the_old_one_is_kept_first() {
    let full = Full::start("roundtrip");
    let mini = Mini::new("roundtrip");
    let peer = mini.pair(&full);
    let ctx = mini.ctx(&peer);
    assert_eq!(done(sync(&ctx, &mini.game)), Done::NoSaves);
    mini.play(&save_bytes(1));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::Sent);
    // There beside its own game (matched by the cartridge's CRC), under its own name.
    assert_eq!(full.save(), Some(save_bytes(1)));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::InStep);
    // Played on there: it comes here, ours to the backups first.
    full.play(&save_bytes(2));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::Fetched);
    assert_eq!(mini.save(), Some(save_bytes(2)));
    assert_eq!(mini.backups(), vec![save_bytes(1)], "the replaced save is kept, byte for byte");
    // Played on here: it goes there, theirs to its backups.
    mini.play(&save_bytes(3));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::Sent);
    assert_eq!(full.save(), Some(save_bytes(3)));
    assert!(full.backups().contains(&save_bytes(2)));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::InStep);
    mini.no_temp_files();
}

#[test]
fn a_save_only_there_comes_to_a_game_that_has_none_here() {
    let full = Full::start("first");
    let mini = Mini::new("first");
    let peer = mini.pair(&full);
    full.play(&save_bytes(7));
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::Fetched);
    assert_eq!(mini.save(), Some(save_bytes(7)));
    assert!(mini.backups().is_empty(), "nothing was here to keep");
}

#[test]
fn played_on_both_asks_and_never_overwrites_without_a_choice() {
    let full = Full::start("conflict");
    let mini = Mini::new("conflict");
    let peer = mini.pair(&full);
    let ctx = mini.ctx(&peer);
    mini.play(&save_bytes(1));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::Sent);
    full.play(&save_bytes(2));
    mini.play(&save_bytes(3));
    let Ok(Look::Ask(q)) = sync(&ctx, &mini.game) else { panic!("played on both: a question") };
    assert_eq!((q.theirs.clone(), mini.save(), full.save()), (save_bytes(2), Some(save_bytes(3)), Some(save_bytes(2))), "nothing replaced by asking");
    // Keep both: neither save changes, theirs is kept here too.
    assert_eq!(answer(&ctx, &mini.game, &q, Choice::KeepBoth), Ok(Done::KeptBoth));
    assert_eq!((mini.save(), full.save()), (Some(save_bytes(3)), Some(save_bytes(2))));
    assert_eq!(mini.backups(), vec![save_bytes(2)]);
    // Asked again next time; now theirs is used here, ours kept first.
    let Ok(Look::Ask(q)) = sync(&ctx, &mini.game) else { panic!("still a question") };
    assert_eq!(answer(&ctx, &mini.game, &q, Choice::UseTheirs), Ok(Done::TookTheirs));
    assert_eq!((mini.save(), full.save()), (Some(save_bytes(2)), Some(save_bytes(2))));
    assert!(mini.backups().contains(&save_bytes(3)), "our save is kept before theirs goes over it");
    // Settled for both: no second question, on either side.
    assert_eq!(done(sync(&ctx, &mini.game)), Done::InStep);
    mini.no_temp_files();
}

#[test]
fn keeping_this_handhelds_save_sends_it_over_theirs_and_theirs_is_kept_on_both() {
    let full = Full::start("keephere");
    let mini = Mini::new("keephere");
    let peer = mini.pair(&full);
    let ctx = mini.ctx(&peer);
    mini.play(&save_bytes(1));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::Sent);
    full.play(&save_bytes(2));
    mini.play(&save_bytes(3));
    let Ok(Look::Ask(q)) = sync(&ctx, &mini.game) else { panic!("a question") };
    assert_eq!(answer(&ctx, &mini.game, &q, Choice::KeepHere), Ok(Done::KeptHere));
    assert_eq!((mini.save(), full.save()), (Some(save_bytes(3)), Some(save_bytes(3))));
    assert!(full.backups().contains(&save_bytes(2)), "theirs kept there");
    assert!(mini.backups().contains(&save_bytes(2)), "and here");
    assert_eq!(done(sync(&ctx, &mini.game)), Done::InStep);
}

#[test]
fn a_save_changed_after_the_question_is_not_replaced_by_the_answer() {
    let full = Full::start("stale");
    let mini = Mini::new("stale");
    let peer = mini.pair(&full);
    let ctx = mini.ctx(&peer);
    mini.play(&save_bytes(1));
    done(sync(&ctx, &mini.game));
    full.play(&save_bytes(2));
    mini.play(&save_bytes(3));
    let Ok(Look::Ask(q)) = sync(&ctx, &mini.game) else { panic!("a question") };
    mini.play(&save_bytes(4));
    assert_eq!(answer(&ctx, &mini.game, &q, Choice::UseTheirs), Err(Fail::Changed));
    assert_eq!(mini.save(), Some(save_bytes(4)));
}

/// A proxy in front of the service that passes everything but cuts the answer to `GET /file` in the middle.
fn cutting_proxy(upstream: SocketAddr) -> SocketAddr {
    proxy(upstream, true, || {})
}

/// A proxy in front of the service: `on_file` runs when a save is asked for (`GET /file`), its answer is cut in the
/// middle with `cut`.
fn proxy(upstream: SocketAddr, cut: bool, on_file: impl Fn() + Send + 'static) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                let n = c.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break req.len();
                }
                req.extend_from_slice(&buf[..n]);
            };
            let cl: usize = String::from_utf8_lossy(&req[..header_end])
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
                })
                .unwrap_or(0);
            while req.len() < header_end + cl {
                let n = c.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let text = String::from_utf8_lossy(&req).to_string();
            let mut up = TcpStream::connect(upstream).unwrap();
            up.write_all(&req).unwrap();
            let mut answer = Vec::new();
            let _ = up.read_to_end(&mut answer);
            if text.starts_with("GET /file") {
                on_file();
            }
            if cut && text.starts_with("GET /file") {
                let _ = c.write_all(&answer[..answer.len() / 2]);
            } else {
                let _ = c.write_all(&answer);
            }
        }
    });
    addr
}

#[test]
fn wifi_gone_in_the_middle_of_a_save_leaves_ours_whole_and_the_next_sync_finishes() {
    let full = Full::start("cut");
    let mini = Mini::new("cut");
    let peer = mini.pair(&full);
    mini.play(&save_bytes(1));
    done(sync(&mini.ctx(&peer), &mini.game));
    full.play(&save_bytes(2));
    let mut cut = peer.clone();
    cut.addr = cutting_proxy(full.addr).to_string();
    assert_eq!(sync(&mini.ctx(&cut), &mini.game), Err(Fail::Unreachable));
    assert_eq!(mini.save(), Some(save_bytes(1)), "ours untouched");
    assert!(mini.backups().is_empty());
    mini.no_temp_files();
    // Wi-Fi back: the same sync goes through.
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::Fetched);
    assert_eq!(mini.save(), Some(save_bytes(2)));
}

#[test]
fn a_handheld_that_stops_answering_ends_the_sync_at_its_deadline() {
    let mini = Mini::new("stall");
    // Accepts, reads, never answers.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for c in l.incoming().flatten() {
            held.push(c);
        }
    });
    mini.play(&save_bytes(1));
    let peer = Peer { id: "STALL".into(), name: "Stall".into(), addr: addr.to_string(), key: [7; 32], proto: 2 };
    let stop = Stop::new(Arc::new(AtomicBool::new(false)), Duration::from_millis(600));
    let link = Link { peer: &peer, me: &mini.me.id, stop: &stop };
    let t0 = Instant::now();
    assert_eq!(link.call("GET", "/game?system=gba&stem=x&ext=srm", b"", MAX_GAME_QUERY, "").map(|_| ()), Err(Fail::TimedOut));
    assert!(t0.elapsed() < Duration::from_secs(3), "no wait past the deadline: {:?}", t0.elapsed());
    // B ends it as well.
    let cancel = Arc::new(AtomicBool::new(true));
    let ctx = Ctx { data: &mini.data, me: &mini.me, peer: &peer, gate: &mini.gate, cancel };
    assert_eq!(sync(&ctx, &mini.game), Err(Fail::Stopped));
    assert_eq!(mini.save(), Some(save_bytes(1)));
}

/// A v2 AEAD server with a paired key that answers `/game`, `/file`, and `/same` as configured.
fn hostile_v2(
    key: [u8; 32],
    server_id: &'static str,
    game_json: String,
    file: Vec<u8>,
    same_status: u16,
) -> SocketAddr {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut r = BufReader::new(&c);
            let mut first = String::new();
            let _ = r.read_line(&mut first);
            let mut parts = first.trim_end().split(' ');
            let method = parts.next().unwrap_or("").to_string();
            let target = parts.next().unwrap_or("").to_string();
            let mut client_id = String::new();
            let mut cnonce = String::new();
            let mut req_head_sig = String::new();
            let mut content_len = 0usize;
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    match k.trim().to_ascii_lowercase().as_str() {
                        "x-pocket-id" => client_id = v.trim().to_string(),
                        "x-pocket-nonce" => cnonce = v.trim().to_string(),
                        "x-pocket-head-sig" => req_head_sig = v.trim().to_string(),
                        "content-length" => content_len = v.trim().parse().unwrap_or(0),
                        _ => {}
                    }
                }
            }
            if content_len > 0 {
                let mut skip = vec![0u8; content_len];
                let _ = r.read_exact(&mut skip);
            }
            let (status, plain) = if target.starts_with("/game") {
                (200u16, game_json.clone().into_bytes())
            } else if target.starts_with("/same") {
                (same_status, Vec::new())
            } else {
                (200u16, file.clone())
            };
            let snonce = "fedcba9876543210fedcba9876543210";
            let challenge = "0123456789abcdef0123456789abcdef";
            let (ct, rhead) = seal_resp_v2(
                &key,
                server_id,
                &client_id,
                status,
                &method,
                &target,
                &cnonce,
                snonce,
                &req_head_sig,
                challenge,
                &plain,
            );
            let mut w = &c;
            let _ = write!(
                w,
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nX-Pocket-Proto: {PROTO_V2}\r\nX-Pocket-SNonce: {snonce}\r\nX-Pocket-Challenge: {challenge}\r\nX-Pocket-Head-Sig: {rhead}\r\n\r\n",
                ct.len()
            );
            let _ = w.write_all(&ct);
        }
    });
    addr
}

#[test]
fn paths_from_the_other_handheld_never_become_paths_here() {
    let mini = Mini::new("hostile");
    let evil = save_bytes(9);
    let sha = ps::sha256_hex(&evil);
    for bad_rel in [
        "../../../Pokemon Emerald (USA).srm",
        "gba/../../Pokemon Emerald (USA).srm",
        "/gba/Pokemon Emerald (USA).srm",
        "gba/a/b/Pokemon Emerald (USA).srm",
        "gba/Pokemon Emerald (USA).state1",
        "gba\\..\\Pokemon Emerald (USA).srm",
    ] {
        let resp = json!({
            "id": "EVIL", "name": "Evil", "busy": false,
            "has_rom": true, "ambiguous": false, "has_rtc": false,
            "unreadable": false, "owned_elsewhere": false, "writable": true,
            "target_rel": bad_rel, "format": "srm",
            "save": {"rel": bad_rel, "crc": null, "size": evil.len(), "mtime": 1, "sha": sha, "vv": "EVIL:5", "asking": null, "marks": []}
        })
        .to_string();
        let key = [3u8; 32];
        let peer = Peer { id: "EVIL".into(), name: "Evil".into(), addr: hostile_v2(key, "EVIL", resp, evil.clone(), 200).to_string(), key, proto: 2 };
        assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Bad), "bad rel {bad_rel} must be rejected");
    }
    assert!(files(&mini.root).iter().all(|p| std::fs::read(p).map_or(true, |b| b != evil)), "the hostile bytes are nowhere");
}

#[test]
fn a_save_whose_bytes_do_not_match_the_index_is_refused() {
    let mini = Mini::new("mismatch");
    mini.play(&save_bytes(1));
    let key = [4u8; 32];
    let unsigned = Peer { id: "EVIL".into(), name: "Evil".into(), addr: hostile_v2([0; 32], "EVIL", "{}".into(), Vec::new(), 200).to_string(), key, proto: 2 };
    assert_eq!(sync(&mini.ctx(&unsigned), &mini.game), Err(Fail::Bad));
    let rec: Value = serde_json::from_slice(&std::fs::read(dir(&mini.data).join("versions.json")).unwrap()).unwrap();
    let writer = rec["writer"].as_str().unwrap().to_string();
    let claimed = save_bytes(2);
    let resp = json!({
        "id": "EVIL", "name": "Evil", "busy": false,
        "has_rom": true, "ambiguous": false, "has_rtc": false,
        "unreadable": false, "owned_elsewhere": false, "writable": true,
        "target_rel": "gba/Pokemon Emerald (USA).srm", "format": "srm",
        "save": {"rel": "gba/Pokemon Emerald (USA).srm", "crc": null, "size": claimed.len(), "mtime": 1,
            "sha": ps::sha256_hex(&claimed), "vv": format!("{writer}:9,EVIL:1"), "asking": null, "marks": []}
    })
    .to_string();
    let peer = Peer { id: "EVIL".into(), name: "Evil".into(), addr: hostile_v2(key, "EVIL", resp, save_bytes(5), 200).to_string(), key, proto: 2 };
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Bad));
    assert_eq!(mini.save(), Some(save_bytes(1)));
    assert!(mini.backups().is_empty());
}

#[test]
fn an_answer_not_signed_with_the_key_is_refused() {
    let mini = Mini::new("unsigned");
    mini.play(&save_bytes(1));
    let resp = json!({"busy": false, "has_rom": true, "writable": true, "save": null}).to_string();
    let peer = Peer { id: "EVIL".into(), name: "Evil".into(), addr: hostile_v2([5; 32], "EVIL", resp, Vec::new(), 200).to_string(), key: [6; 32], proto: 2 };
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Bad));
}

#[test]
fn an_index_over_the_cap_stops_cleanly_and_a_busy_handheld_is_left_alone() {
    let mini = Mini::new("big");
    mini.play(&save_bytes(1));
    let big_resp = format!("{{\"busy\":false,\"pad\":\"{}\",\"save\":null}}", "x".repeat(MAX_GAME_QUERY + 1024));
    let key = [8u8; 32];
    let peer = Peer { id: "BIG".into(), name: "Big".into(), addr: hostile_v2(key, "BIG", big_resp, Vec::new(), 200).to_string(), key, proto: 2 };
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::IndexTooBig));
    assert_eq!(mini.save(), Some(save_bytes(1)));

    // `parse_index` cap still enforced too.
    let huge_index = vec![b' '; MAX_INDEX + 1];
    assert_eq!(parse_index(&huge_index, "gba"), Err(Fail::IndexTooBig));

    let full = Full::start("busy");
    let peer = mini.pair(&full);
    full.busy.store(true, Ordering::Relaxed);
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::BusyThere));
    assert_eq!(full.save(), None, "nothing written while a game runs there");
}

#[test]
fn a_game_started_here_closes_the_gate_before_a_save_comes() {
    let full = Full::start("gate");
    let mini = Mini::new("gate");
    let peer = mini.pair(&full);
    mini.play(&save_bytes(1));
    done(sync(&mini.ctx(&peer), &mini.game));
    full.play(&save_bytes(2));
    mini.gate.close();
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Stopped));
    assert_eq!(mini.save(), Some(save_bytes(1)));
    mini.gate.open();
    // A game starts while their save is on its way: it is not written.
    let gate = mini.gate.clone();
    let mut late = peer.clone();
    late.addr = proxy(full.addr, false, move || gate.close()).to_string();
    assert_eq!(sync(&mini.ctx(&late), &mini.game), Err(Fail::Stopped));
    assert_eq!(mini.save(), Some(save_bytes(1)), "no write after the gate closed");
    assert!(mini.backups().is_empty());
    mini.gate.open();
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::Fetched);
}

#[test]
fn a_save_comes_only_under_the_cards_player_lock_and_never_over_an_unfinished_restore() {
    let full = Full::start("cardlock");
    let mini = Mini::new("cardlock");
    let peer = mini.pair(&full);
    mini.play(&save_bytes(1));
    done(sync(&mini.ctx(&peer), &mini.game));
    full.play(&save_bytes(2));
    // RomM's sync, the built-in player or a restore holds the card's lock: nothing is written, nothing is lost.
    let held = crate::savecare::lock(&mini.sd, &mini.data).unwrap();
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Locked));
    assert_eq!(mini.save(), Some(save_bytes(1)));
    drop(held);
    // An interrupted restore whose journal does not read: games wait, and so does the save from there.
    let journal = mini.data.join("restore-journal.json");
    std::fs::write(&journal, b"not a journal").unwrap();
    assert!(matches!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Disk(_))));
    assert_eq!(mini.save(), Some(save_bytes(1)), "no write while a restore is unfinished");
    assert!(mini.backups().is_empty());
    std::fs::remove_file(&journal).unwrap();
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::Fetched);
    assert_eq!(mini.save(), Some(save_bytes(2)));
    mini.no_temp_files();
}

#[test]
fn clock_games_other_sizes_and_other_systems_are_left_out() {
    let full = Full::start("limits");
    let mini = Mini::new("limits");
    let peer = mini.pair(&full);
    // Another emulator's size there.
    mini.play(&save_bytes(1));
    full.play(&save_bytes(2)[..4096]);
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::SizeDiffers));
    assert_eq!((mini.save(), full.save().map(|b| b.len())), (Some(save_bytes(1)), Some(4096)));
    // A clock file there.
    std::fs::write(full.roms.join("gba/Emerald.rtc"), b"clock").unwrap();
    full.play(&save_bytes(1));
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Clock));
    // A clock file here.
    std::fs::remove_file(full.roms.join("gba/Emerald.rtc")).unwrap();
    std::fs::write(&mini.game.rtc, b"clock").unwrap();
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Clock));
    // A system outside the list.
    let rom = mini.sd.join("Roms/PS/Game.chd");
    assert_eq!(Game::at(&mini.sd, "psx", &rom, mini.sd.join("Saves/x/Game.srm"), mini.sd.join("Saves/x/Game.rtc")), Err(Fail::System));
}

#[test]
fn a_save_place_through_a_link_or_outside_the_card_is_refused() {
    let mini = Mini::new("links");
    let rom = mini.game.rom.clone();
    let outside = mini.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    // A link on the way to the save.
    let linked = mini.sd.join("Saves/CurrentProfile/saves/link");
    std::fs::create_dir_all(linked.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &linked).unwrap();
    let at = |dir: &Path| Game::at(&mini.sd, "gba", &rom, dir.join("Pokemon Emerald (USA).srm"), dir.join("Pokemon Emerald (USA).rtc"));
    assert!(matches!(at(&linked), Err(Fail::Unclear(_))));
    // Outside the card, and back out of it.
    assert!(matches!(at(&outside), Err(Fail::Unclear(_))));
    assert!(matches!(at(&mini.sd.join("Saves/../../outside")), Err(Fail::Unclear(_))));
    // Another game's name.
    let dir = mini.sd.join("Saves/CurrentProfile/saves/gpSP");
    assert!(matches!(Game::at(&mini.sd, "gba", &rom, dir.join("Other.srm"), dir.join("Other.rtc")), Err(Fail::Unclear(_))));
    // The backups folder a link: the backup is refused, nothing written through it.
    let g = mini.game.clone();
    std::fs::create_dir_all(g.backups.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &g.backups).unwrap();
    assert!(matches!(backup(&g, "here", b"x"), Err(Fail::Unclear(_))));
    assert!(files(&outside).is_empty());
}

#[test]
fn the_index_keeps_only_the_games_system_and_well_formed_saves() {
    let sha = "a".repeat(64);
    let e = |rel: &str| json!({"rel": rel, "crc": 5, "size": 3, "mtime": 1, "sha": sha, "vv": "A:1", "asking": null, "marks": []});
    let body = json!({"id": "X", "name": "Y", "busy": true, "extra": {"deep": [1, 2]},
                      "saves": [e("gba/A.srm"), e("GBA/B.srm"), e("snes/C.srm"), e("gba/../D.srm"), {"rel": "gba/E.srm"}]});
    assert_eq!(parse_index(body.to_string().as_bytes(), "gba"), Err(Fail::Bad));
    let body = json!({"busy": true, "saves": [e("gba/A.srm"), e("GBA/B.srm"), e("snes/C.srm"), e("gba/../D.srm")]});
    let (busy, saves) = parse_index(body.to_string().as_bytes(), "gba").unwrap();
    assert!(busy);
    assert_eq!(saves.iter().map(|s| s.rel.as_str()).collect::<Vec<_>>(), ["gba/A.srm", "GBA/B.srm"]);
}

#[test]
fn v2_channel_authenticates_headers_and_encrypts_payloads() {
    let key = [1u8; 32];
    let cnonce = "00112233445566778899aabbccddeeff";
    let snonce = "ffeeddccbbaa99887766554433221100";
    let (ct, head_sig) = seal_req_v2(&key, "MINI1", "BRICK1", "PUT", "/file?rel=gba/A.srm", cnonce, "ch1", b"secret-save");
    assert_eq!(head_sig.len(), 64);
    assert!(!ct.windows(11).any(|w| w == b"secret-save"), "payload must be encrypted");
    assert_eq!(
        open_req_v2(&key, "MINI1", "BRICK1", "PUT", "/file?rel=gba/A.srm", cnonce, "ch1", &ct),
        Some(b"secret-save".to_vec())
    );
    assert_eq!(open_req_v2(&key, "MINI1", "OTHER", "PUT", "/file?rel=gba/A.srm", cnonce, "ch1", &ct), None);
    assert_ne!(
        sign_req_head_v2(&key, "MINI1", "BRICK1", "PUT", "/file?rel=gba/A.srm", cnonce, "ch1", ct.len()),
        sign_req_head_v2(&key, "MINI1", "BRICK1", "PUT", "/file?rel=gba/B.srm", cnonce, "ch1", ct.len())
    );
    let (rct, rhead) = seal_resp_v2(&key, "BRICK1", "MINI1", 200, "GET", "/game", cnonce, snonce, &head_sig, "ch2", b"ok");
    assert_eq!(
        open_resp_v2(&key, "BRICK1", "MINI1", 200, "GET", "/game", cnonce, snonce, &head_sig, "ch2", &rct),
        Some(b"ok".to_vec())
    );
    assert_ne!(
        rhead,
        sign_resp_head_v2(&key, "BRICK1", "MINI1", 409, "GET", "/game", cnonce, snonce, &head_sig, "ch2", rct.len())
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Hardening E2E regression tests (PAKE, replay, header DoS, RTC, DirFd, unreadable saves, crash journal, conflicts)

#[test]
fn pairing_hides_pin_and_key_on_the_wire_binds_expected_id_and_sets_0600() {
    use std::os::unix::fs::PermissionsExt;
    let full = Full::start("pake-wire");
    let mini = Mini::new("pake-wire");
    let wire_log = Arc::new(Mutex::new(Vec::<u8>::new()));
    let log_clone = wire_log.clone();
    let upstream = full.addr;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for c in listener.incoming().flatten() {
            let mut c = c;
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                let n = c.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break req.len();
                }
                req.extend_from_slice(&buf[..n]);
            };
            let cl: usize = String::from_utf8_lossy(&req[..header_end])
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
                })
                .unwrap_or(0);
            while req.len() < header_end + cl {
                let n = c.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            log_clone.lock().unwrap().extend_from_slice(&req);
            let mut up = TcpStream::connect(upstream).unwrap();
            up.write_all(&req).unwrap();
            let mut ans = Vec::new();
            let _ = up.read_to_end(&mut ans);
            log_clone.lock().unwrap().extend_from_slice(&ans);
            let _ = c.write_all(&ans);
        }
    });

    let code = full.show_code();
    let cancel = Arc::new(AtomicBool::new(false));
    // Wrong discovery expected_id MUST be refused before finishing.
    assert_eq!(
        pair_expected(&mini.data, &mini.me, proxy_addr, &code, Some("WRONGID"), &cancel).map(|_| ()),
        Err(Fail::Bad)
    );
    // Matching expected_id succeeds via CPace v2.
    let peer = pair_expected(&mini.data, &mini.me, proxy_addr, &code, Some("BRICK1"), &cancel).unwrap();
    let captured = wire_log.lock().unwrap().clone();
    let captured_str = String::from_utf8_lossy(&captured);
    assert!(!captured_str.contains(&code), "pairing PIN must NEVER cross the wire in plaintext");
    let key_hex = hex(&peer.key);
    assert!(!captured_str.contains(&key_hex), "permanent key hex must NEVER cross the wire");
    assert!(!captured.windows(32).any(|w| w == peer.key), "raw permanent key must NEVER cross the wire");

    // peers.json on Mini MUST have mode 0600.
    let mode = std::fs::metadata(dir(&mini.data).join("peers.json")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "peers.json must be mode 0600");
}

#[test]
fn replayed_response_and_unauthenticated_401_are_refused_without_forgetting_peer() {
    let full = Full::start("replay-401");
    let mini = Mini::new("replay-401");
    let peer = mini.pair(&full);
    full.play(&save_bytes(7));

    // 1. Capture one real encrypted GET /game response, then replay it verbatim to a second request:
    //    fresh client nonce (cnonce) binds the response MAC & AEAD, so the replay MUST fail!
    let saved_resp = Arc::new(Mutex::new(None::<Vec<u8>>));
    let sr = saved_resp.clone();
    let upstream = full.addr;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let replay_addr = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut c = c;
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            let header_end = loop {
                if let Some(pos) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                let n = c.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break req.len();
                }
                req.extend_from_slice(&buf[..n]);
            };
            let cl: usize = String::from_utf8_lossy(&req[..header_end])
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
                })
                .unwrap_or(0);
            while req.len() < header_end + cl {
                let n = c.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let cached = sr.lock().unwrap().clone();
            if let Some(replayed) = cached {
                let _ = c.write_all(&replayed);
            } else {
                let mut up = TcpStream::connect(upstream).unwrap();
                up.write_all(&req).unwrap();
                let mut ans = Vec::new();
                let _ = up.read_to_end(&mut ans);
                *sr.lock().unwrap() = Some(ans.clone());
                let _ = c.write_all(&ans);
            }
        }
    });

    let mut via_replay = peer.clone();
    via_replay.addr = replay_addr.to_string();
    let stop = Stop::new(Arc::new(AtomicBool::new(false)), Duration::from_secs(5));
    let link = Link { peer: &via_replay, me: &mini.me.id, stop: &stop };
    let target = "/game?system=gba&stem=Pokemon%20Emerald%20(USA)&ext=srm";
    assert!(link.call("GET", target, b"", MAX_GAME_QUERY, "").is_ok(), "first live call succeeds");
    assert_eq!(link.call("GET", target, b"", MAX_GAME_QUERY, "").map(|_| ()), Err(Fail::Bad), "replayed response MUST fail");

    // 2. Spoofed unauthenticated HTTP 401 -> Mini returns Fail::Bad (NOT Fail::Unpaired) and keeps peer key!
    let l401 = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr401 = l401.local_addr().unwrap();
    std::thread::spawn(move || {
        for mut c in l401.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let _ = c.read(&mut buf);
            let _ = c.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n");
        }
    });
    let mut spoofed = peer.clone();
    spoofed.addr = addr401.to_string();
    assert_eq!(sync(&mini.ctx(&spoofed), &mini.game), Err(Fail::Bad));
    assert_eq!(paired(&mini.data).map(|p| p.key), Some(peer.key), "spoofed 401 must never wipe paired key");
}

#[test]
fn hostile_oversized_headers_and_ambiguous_framing_fail_cleanly_on_mini() {
    let mini = Mini::new("hdr-dos");
    let cases: Vec<Vec<u8>> = vec![
        // 1. 32 KiB header line with no CRLF.
        format!("HTTP/1.1 200 OK\r\nX-Flood: {}", "a".repeat(32 * 1024)).into_bytes(),
        // 2. Duplicate Content-Length.
        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}".to_vec(),
        // 3. Transfer-Encoding chunked.
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".to_vec(),
    ];
    for raw in cases {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let _ = c.write_all(&raw);
            }
        });
        let peer = Peer { id: "BAD".into(), name: "Bad".into(), addr: addr.to_string(), key: [9; 32], proto: 2 };
        assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Bad));
    }
}

#[test]
fn orphan_server_rtc_late_local_rtc_and_mbc3_timer_rom_are_all_blocked() {
    // 1. Server has ONLY `gba/Emerald.rtc` (NO `.srm` yet!): Mini push MUST fail with Fail::Clock
    //    and write NO `.srm` on the server!
    let full = Full::start("rtc-orphan");
    let mini = Mini::new("rtc-orphan");
    let peer = mini.pair(&full);
    std::fs::write(full.roms.join("gba/Emerald.rtc"), b"server-only-clock").unwrap();
    mini.play(&save_bytes(1));
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Clock));
    assert_eq!(full.save(), None, "orphan server .rtc must block SRAM-only push");

    // 2. Late local `.rtc` added AFTER Look::Ask and BEFORE answer(UseTheirs): refused inside Gate!
    std::fs::remove_file(full.roms.join("gba/Emerald.rtc")).unwrap();
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::Sent);
    full.play(&save_bytes(2));
    mini.play(&save_bytes(3));
    let Ok(Look::Ask(q)) = sync(&mini.ctx(&peer), &mini.game) else { panic!("expected conflict") };
    std::fs::write(&mini.game.rtc, b"late-local-clock").unwrap();
    assert_eq!(answer(&mini.ctx(&peer), &mini.game, &q, Choice::UseTheirs), Err(Fail::Clock));
    assert_eq!(mini.save(), Some(save_bytes(3)), "late local .rtc must block UseTheirs");

    // 3. GB/GBC ROM with real Nintendo logo header + MBC3+TIMER+RAM+BATTERY (0x10 at 0x0147) blocked proactively!
    let mut crystal_rom = vec![0u8; 0x200];
    crystal_rom[0x0104..0x010C].copy_from_slice(&[0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B]);
    crystal_rom[0x0147] = 0x10;
    std::fs::create_dir_all(mini.sd.join("Roms/GBC")).unwrap();
    let gbc_rom = mini.sd.join("Roms/GBC/Pokemon Crystal.gbc");
    std::fs::write(&gbc_rom, &crystal_rom).unwrap();
    let saves = mini.sd.join("Saves/CurrentProfile/saves/Gambatte");
    let gbc_game = Game::at(&mini.sd, "gbc", &gbc_rom, saves.join("Pokemon Crystal.srm"), saves.join("Pokemon Crystal.rtc")).unwrap();
    assert_eq!(sync(&mini.ctx(&peer), &gbc_game), Err(Fail::Clock));
}

#[test]
fn symlink_swap_after_game_validation_and_server_symlink_are_refused() {
    let full = Full::start("sym-toctou");
    let mini = Mini::new("sym-toctou");
    let peer = mini.pair(&full);
    let outside = mini.root.join("outside-target");
    std::fs::create_dir_all(&outside).unwrap();

    // Swap Mini's save dir to a symlink AFTER Game::at already succeeded!
    full.play(&save_bytes(5));
    let save_dir = mini.game.save.parent().unwrap();
    std::fs::create_dir_all(save_dir.parent().unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(save_dir);
    std::os::unix::fs::symlink(&outside, save_dir).unwrap();
    assert!(sync(&mini.ctx(&peer), &mini.game).is_err());
    assert!(files(&outside).is_empty(), "symlink swap after Game::at must NEVER escape card");

    // Restore Mini save dir, swap Server's gba dir to a symlink outside server roms!
    std::fs::remove_file(save_dir).unwrap();
    mini.play(&save_bytes(6));
    let srv_outside = full.root.join("srv-outside");
    std::fs::create_dir_all(&srv_outside).unwrap();
    std::fs::write(srv_outside.join("Emerald.gba"), ROM).unwrap();
    std::fs::remove_dir_all(full.roms.join("gba")).unwrap();
    std::os::unix::fs::symlink(&srv_outside, full.roms.join("gba")).unwrap();
    assert!(sync(&mini.ctx(&peer), &mini.game).is_err());
    assert!(!srv_outside.join("Emerald.srm").exists(), "server must NEVER write through symlinked dir");
}

#[test]
fn server_unreadable_save_is_never_overwritten_by_mini() {
    let full = Full::start("unreadable-e2e");
    let mini = Mini::new("unreadable-e2e");
    let peer = mini.pair(&full);
    // Create an oversize existing save (> 16 MiB, sparse) on the server so probe_save returns Unreadable
    // deterministically even when tests run as root inside a container.
    let srv_save = full.roms.join("gba/Emerald.srm");
    {
        let mut f = std::fs::File::create(&srv_save).unwrap();
        f.write_all(b"untouchable-server-save").unwrap();
        f.set_len(ps::MAX_SAVE + 1).unwrap();
    }
    mini.play(&save_bytes(1));
    let res = sync(&mini.ctx(&peer), &mini.game);
    assert!(res.is_err(), "sync must fail when server save is unreadable, got {res:?}");
    assert_eq!(std::fs::metadata(&srv_save).unwrap().len(), ps::MAX_SAVE + 1);
    let mut head = [0u8; 23];
    std::fs::File::open(&srv_save).unwrap().read_exact(&mut head).unwrap();
    assert_eq!(&head, b"untouchable-server-save");
}

#[test]
fn crash_between_local_save_rename_and_record_update_recovers_cleanly() {
    let full = Full::start("tx-recover");
    let mini = Mini::new("tx-recover");
    let peer = mini.pair(&full);
    mini.play(&save_bytes(1));
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::Sent);
    full.play(&save_bytes(2));

    // Simulate power loss immediately after the new save is renamed into place, BEFORE versions.json commits!
    set_crash_before_record(true);
    let crashed = sync(&mini.ctx(&peer), &mini.game);
    set_crash_before_record(false);
    assert!(matches!(crashed, Err(Fail::Disk(_)) | Err(Fail::Record)), "simulated crash must fail at record step, got {crashed:?}");
    assert_eq!(mini.save(), Some(save_bytes(2)), "new save was already renamed onto card");
    assert!(dir(&mini.data).join("tx.json").exists(), "tx.json must persist for recovery");

    // Next sync automatically recovers tx.json into versions.json -> InStep (no false conflict!).
    assert_eq!(done(sync(&mini.ctx(&peer), &mini.game)), Done::InStep);
    assert!(!dir(&mini.data).join("tx.json").exists(), "tx.json cleared after recovery");
    assert_eq!(mini.save(), Some(save_bytes(2)));
    assert_eq!(full.save(), Some(save_bytes(2)));
}

#[test]
fn conflict_answer_detects_remote_change_same_failure_and_cancel() {
    let full = Full::start("conflict-hard");
    let mini = Mini::new("conflict-hard");
    let peer = mini.pair(&full);
    let ctx = mini.ctx(&peer);
    mini.play(&save_bytes(1));
    assert_eq!(done(sync(&ctx, &mini.game)), Done::Sent);
    full.play(&save_bytes(2));
    mini.play(&save_bytes(3));
    let Ok(Look::Ask(q)) = sync(&ctx, &mini.game) else { panic!("expected conflict") };

    // 1. Remote changes while the choice dialog is open -> answer(UseTheirs) MUST refuse with Fail::Changed!
    full.play(&save_bytes(9));
    assert_eq!(answer(&ctx, &mini.game, &q, Choice::UseTheirs), Err(Fail::Changed));
    assert_eq!(mini.save(), Some(save_bytes(3)), "local save untouched when remote changed");

    // 2. Hostile server fails POST /same with 409:
    //    - sync() when bytes already match MUST NOT silently return Done::InStep (returns Err(Fail::Changed)).
    //    - answer(UseTheirs) applies locally and honestly returns Ok(Done::TookTheirsLocal).
    let mini2 = Mini::new("same-409");
    mini2.play(&save_bytes(1));
    let key = [0x42u8; 32];
    let sha1 = ps::sha256_hex(&save_bytes(1));
    let same_game = json!({
        "id": "S409", "name": "S409", "busy": false,
        "has_rom": true, "ambiguous": false, "has_rtc": false,
        "unreadable": false, "owned_elsewhere": false, "writable": true,
        "target_rel": "gba/Emerald.srm", "format": "srm",
        "save": {"rel": "gba/Emerald.srm", "crc": null, "size": 8192, "mtime": 1, "sha": sha1, "vv": "S409:1", "asking": null, "marks": []}
    })
    .to_string();
    let p409 = Peer {
        id: "S409".into(),
        name: "S409".into(),
        addr: hostile_v2(key, "S409", same_game, save_bytes(1), 409).to_string(),
        key,
        proto: 2,
    };
    assert_eq!(sync(&mini2.ctx(&p409), &mini2.game), Err(Fail::Changed), "failed /same must not be silently ignored");

    // Now conflict case where /same returns 409 after local commit:
    let sha2 = ps::sha256_hex(&save_bytes(2));
    let conflict_game = json!({
        "id": "S409", "name": "S409", "busy": false,
        "has_rom": true, "ambiguous": false, "has_rtc": false,
        "unreadable": false, "owned_elsewhere": false, "writable": true,
        "target_rel": "gba/Emerald.srm", "format": "srm",
        "save": {"rel": "gba/Emerald.srm", "crc": null, "size": 8192, "mtime": 1, "sha": sha2, "vv": "S409:2", "asking": null, "marks": []}
    })
    .to_string();
    let p409c = Peer {
        id: "S409".into(),
        name: "S409".into(),
        addr: hostile_v2(key, "S409", conflict_game, save_bytes(2), 409).to_string(),
        key,
        proto: 2,
    };
    let Ok(Look::Ask(q2)) = sync(&mini2.ctx(&p409c), &mini2.game) else { panic!("expected conflict") };
    assert_eq!(answer(&mini2.ctx(&p409c), &mini2.game, &q2, Choice::UseTheirs), Ok(Done::TookTheirsLocal));
    assert_eq!(mini2.save(), Some(save_bytes(2)));

    // 3. Cancel set mid-download (on GET /file) aborts BEFORE writing local save!
    let full3 = Full::start("cancel-mid");
    let mini3 = Mini::new("cancel-mid");
    let peer3 = mini3.pair(&full3);
    mini3.play(&save_bytes(1));
    assert_eq!(done(sync(&mini3.ctx(&peer3), &mini3.game)), Done::Sent);
    full3.play(&save_bytes(2));
    let cancel = Arc::new(AtomicBool::new(false));
    let c_clone = cancel.clone();
    let mut via_cancel = peer3.clone();
    via_cancel.addr = proxy(full3.addr, false, move || c_clone.store(true, Ordering::Relaxed)).to_string();
    let ctx3 = Ctx { data: &mini3.data, me: &mini3.me, peer: &via_cancel, gate: &mini3.gate, cancel };
    assert_eq!(sync(&ctx3, &mini3.game), Err(Fail::Stopped));
    assert_eq!(mini3.save(), Some(save_bytes(1)), "cancel before commit must leave local save untouched");
}

#[test]
fn mini_refuses_push_when_server_has_no_rom_or_ambiguous_roms() {
    let full = Full::start("no-rom");
    let mini = Mini::new("no-rom");
    let peer = mini.pair(&full);
    mini.play(&save_bytes(1));

    // Remove the ROM from the server: push MUST refuse with NoGameThere and write no stray save!
    std::fs::remove_file(full.roms.join("gba/Emerald.gba")).unwrap();
    assert_eq!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::NoGameThere));
    assert!(files(&full.roms).is_empty(), "no stray .srm created without matching ROM");

    // Put TWO different ROM filenames with the identical CRC on the server: ambiguous -> Unclear!
    std::fs::write(full.roms.join("gba/Emerald A.gba"), ROM).unwrap();
    std::fs::write(full.roms.join("gba/Emerald B.gba"), ROM).unwrap();
    assert!(matches!(sync(&mini.ctx(&peer), &mini.game), Err(Fail::Unclear(_))));
    assert!(!full.roms.join("gba/Emerald A.srm").exists());
    assert!(!full.roms.join("gba/Emerald B.srm").exists());
}

#[test]
fn mini_detects_v1_incompatible_peer_and_forces_legacy_v1_key_repair() {
    let mini = Mini::new("v1-compat");
    mini.play(&save_bytes(1));

    // 1. Pairing against a legacy v1 server (bare 401 on /pair/v2/init) or 426 returns Fail::Incompatible.
    for raw in [
        "HTTP/1.1 401 Unpaired\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        "HTTP/1.1 426 Upgrade\r\nX-Pocket-Proto: 2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    ] {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        let reply = raw.to_string();
        let srv = std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                let mut buf = [0u8; 2048];
                let _ = c.read(&mut buf);
                let _ = c.write_all(reply.as_bytes());
            }
        });
        let cancel = Arc::new(AtomicBool::new(false));
        assert_eq!(pair(&mini.data, &mini.me, addr, "123456", &cancel), Err(Fail::Incompatible));
        let _ = srv.join();
    }

    // 2. Syncing against a 426 Upgrade server returns Fail::Incompatible without modifying save.
    let l426 = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr426 = l426.local_addr().unwrap();
    let srv426 = std::thread::spawn(move || {
        if let Ok((mut c, _)) = l426.accept() {
            let mut buf = [0u8; 2048];
            let _ = c.read(&mut buf);
            let _ = c.write_all(b"HTTP/1.1 426 Upgrade\r\nX-Pocket-Proto: 2\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let p426 = Peer { id: "OLD426".into(), name: "Old".into(), addr: addr426.to_string(), key: [7; 32], proto: 2 };
    assert_eq!(sync(&mini.ctx(&p426), &mini.game), Err(Fail::Incompatible));
    let _ = srv426.join();

    // 3. Legacy v1 peers.json (no "v" field) loads with proto=1, refuses sync with Fail::Unpaired
    //    without deleting peers.json or saves, and works cleanly after v2 CPace re-pairing.
    let full = Full::start("v1-repair");
    std::fs::create_dir_all(dir(&mini.data)).unwrap();
    let legacy_path = dir(&mini.data).join("peers.json");
    let raw = json!({"peers": [{"id": full.svc.store.me.id, "name": "Full", "addr": full.addr.to_string(), "key": hex(&[0x55; 32])}]});
    std::fs::write(&legacy_path, raw.to_string()).unwrap();
    let legacy_peer = paired(&mini.data).expect("legacy peer preserved on disk");
    assert_eq!(legacy_peer.proto, 1);
    assert!(!legacy_peer.is_v2());
    assert_eq!(sync(&mini.ctx(&legacy_peer), &mini.game), Err(Fail::Unpaired));
    assert!(legacy_path.exists(), "legacy peers.json kept intact");
    assert_eq!(mini.save(), Some(save_bytes(1)));

    // Re-pair via CPace v2 -> persisted with "v": 2 and sync succeeds!
    let fresh_peer = mini.pair(&full);
    assert_eq!(fresh_peer.proto, 2);
    assert!(paired(&mini.data).is_some_and(|p| p.is_v2()));
    assert_eq!(done(sync(&mini.ctx(&fresh_peer), &mini.game)), Done::Sent);
    assert_eq!(full.save(), Some(save_bytes(1)));
}
