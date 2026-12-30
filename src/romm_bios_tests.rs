//! `romm_bios`'s tests against a made-up RomM that answers real HTTP on a local port ([`Mock`]), through the plain HTTP
//! client a Pocket uses (`romm_net::Plain`). The same against a real RomM: tests/romm_server.rs.

use super::*;
use crate::library::SysInfo;
use crate::romm_net::Plain;
use crate::testutil::TestDir;
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// A RomM on 127.0.0.1: (path with its query, status, body) per route, 404 for anything else; every path asked is kept.
pub(crate) struct Mock {
    pub(crate) server: String,
    pub(crate) asked: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl Mock {
    pub(crate) fn new(routes: Vec<(String, u16, Vec<u8>)>) -> Mock {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let (asked, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
        let (a, st) = (asked.clone(), stop.clone());
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut c) = conn else { continue };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && c.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let line = String::from_utf8_lossy(&head).lines().next().unwrap_or_default().to_string();
                let path = line.split(' ').nth(1).unwrap_or_default().to_string();
                a.lock().unwrap().push(path.clone());
                let (status, body) = routes.iter().find(|(p, _, _)| *p == path).map(|(_, s, b)| (*s, b.clone())).unwrap_or((404, br#"{"detail":"Not Found"}"#.to_vec()));
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = c.write_all(&body);
            }
        });
        Mock { server, asked, stop }
    }

    pub(crate) fn asked(&self, prefix: &str) -> usize {
        self.asked.lock().unwrap().iter().filter(|p| p.starts_with(prefix)).count()
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = std::net::TcpStream::connect(self.server.trim_start_matches("http://"));
    }
}

const TOKEN: &str = "example_token_0123456789abcdef";

fn systems(root: &Path) -> Vec<SysInfo> {
    let sys = |id: &str, name: &str| SysInfo { id: id.into(), name: name.into(), folder: format!("roms/{id}"), path: root.join(id), extensions: vec!["zip".into()] };
    vec![sys("psx", "PlayStation"), sys("gba", "Game Boy Advance"), sys("dreamcast", "Dreamcast"), sys("segacd", "Sega CD")]
}

const PLATFORMS: &str = r#"[{"id":1,"slug":"psx","fs_slug":"psx","name":"PlayStation"},
    {"id":2,"slug":"gba","fs_slug":"gba","name":"Game Boy Advance"},
    {"id":3,"slug":"ps5","fs_slug":"ps5","name":"PlayStation 5"},
    {"id":4,"slug":"dc","fs_slug":"dreamcast","name":"Dreamcast"},
    {"id":5,"slug":"segacd","fs_slug":"segacd","name":"Sega CD"}]"#;

fn fw(id: u64, platform: u64, name: &str, bytes: &[u8]) -> String {
    format!(r#"{{"id":{id},"platform_id":{platform},"file_name":{},"file_size_bytes":{},"md5_hash":"{}","missing_from_fs":false,"file_path":"bios/x","crc_hash":"0","sha1_hash":"0"}}"#, serde_json::to_string(name).unwrap(), bytes.len(), crate::md5::hex(bytes))
}

/// RomM with these BIOS files: (id, platform, name, bytes); each file's content route under RomM's name.
fn romm_with(files: &[(u64, u64, &str, Vec<u8>)]) -> Mock {
    let list = format!("[{}]", files.iter().map(|(id, p, n, b)| fw(*id, *p, n, b)).collect::<Vec<_>>().join(","));
    let mut routes = vec![("/api/platforms".to_string(), 200, PLATFORMS.as_bytes().to_vec()), ("/api/firmware".to_string(), 200, list.into_bytes())];
    for (id, _, name, bytes) in files {
        routes.push((format!("/api/firmware/{id}/content/{}", encode_segment(name)), 200, bytes.clone()));
    }
    Mock::new(routes)
}

fn run(m: &Mock, data: &Path, only: Option<&str>, bios: &[PathBuf]) -> Result<Report, Failure> {
    let sys = systems(data);
    fetch_missing(&Plain::new(), &m.server, TOKEN, data, &sys, only, bios, &AtomicBool::new(false), &|_, _| {})
}

/// Every file under `dir`, relative, sorted (what a player would find on the card).
fn files_under(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, d: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn the_settings_button_brings_every_missing_bios_and_keeps_the_ones_on_the_card() {
    let d = TestDir::new("romm-bios-all");
    let bios = d.join("roms/bios");
    std::fs::create_dir_all(&bios).unwrap();
    // The player's own PlayStation BIOS, different bytes from RomM's: it stays exactly as it is.
    std::fs::write(bios.join("scph5501.bin"), b"players own copy").unwrap();
    let m = romm_with(&[
        (1, 1, "scph5501.bin", vec![1; 512]),
        (2, 2, "gba_bios.bin", vec![2; 16384]),
        (3, 4, "dc_boot.bin", vec![3; 2048]),
        (4, 3, "ps5_firmware.pup", vec![4; 64]),
    ]);
    let r = run(&m, &d, None, &[bios.clone()]).unwrap();
    assert_eq!(std::fs::read(bios.join("scph5501.bin")).unwrap(), b"players own copy", "never replaced");
    assert_eq!(std::fs::read(bios.join("gba_bios.bin")).unwrap(), vec![2; 16384]);
    assert_eq!(std::fs::read(bios.join("dc/dc_boot.bin")).unwrap(), vec![3; 2048], "Dreamcast's in dc/, where Flycast reads it");
    assert_eq!(files_under(&bios), ["dc/dc_boot.bin", "gba_bios.bin", "scph5501.bin"], "nothing for a system this Pocket doesn't play, no part left");
    assert_eq!(words(&Ok(r.clone())), ["2 BIOS files downloaded."]);
    assert_eq!((r.already, r.failed), (1, 0));
    assert_eq!(m.asked("/api/firmware/1/"), 0, "a file on the card isn't even asked for");
    // Again: nothing new.
    let again = run(&m, &d, None, &[bios.clone()]).unwrap();
    assert_eq!(words(&Ok(again)), ["All BIOS files are already on this Pocket."]);
}

#[test]
fn a_file_there_in_other_letters_or_another_bios_folder_counts_as_there() {
    let d = TestDir::new("romm-bios-case");
    let (first, second) = (d.join("ROMs/bios"), d.join("card/ROMs/BIOS"));
    std::fs::create_dir_all(first.join("DC")).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(first.join("DC/DC_BOOT.BIN"), b"mine").unwrap();
    std::fs::write(second.join("GBA_BIOS.BIN"), b"mine too").unwrap();
    let m = romm_with(&[(2, 2, "gba_bios.bin", vec![2; 100]), (3, 4, "dc_boot.bin", vec![3; 100])]);
    let r = run(&m, &d, None, &[first.clone(), second.clone()]).unwrap();
    assert_eq!((r.downloaded.len(), r.already), (0, 2));
    assert_eq!(files_under(&first), ["DC/DC_BOOT.BIN"]);
    assert_eq!(files_under(&second), ["GBA_BIOS.BIN"]);
}

#[test]
fn names_that_would_leave_the_bios_folder_are_never_written() {
    let d = TestDir::new("romm-bios-names");
    let bios = d.join("roms/bios");
    std::fs::create_dir_all(&bios).unwrap();
    let bad = ["../escape.bin", "..", ".", "dc/../../x.bin", "a/b.bin", "..\\up.bin", "C:\\x.bin", ".hidden.bin", "", " spaced.bin", "nul\0.bin"];
    let mut files: Vec<(u64, u64, &str, Vec<u8>)> = bad.iter().enumerate().map(|(i, n)| (10 + i as u64, 2, *n, vec![9; 8])).collect();
    files.push((99, 2, "gba_bios.bin", vec![2; 8]));
    let m = romm_with(&files);
    let r = run(&m, &d, None, &[bios.clone()]).unwrap();
    assert_eq!(r.unsafe_names, bad.len());
    assert_eq!(files_under(&d), ["roms/bios/gba_bios.bin"], "nothing anywhere else, not even a part");
    for n in bad {
        assert_eq!(place(n), None, "{n:?}");
    }
}

#[test]
fn known_files_go_where_and_as_the_emulators_look_for_them() {
    for (romm, here) in [
        ("dc_boot.bin", "dc/dc_boot.bin"),
        ("DC_FLASH.BIN", "dc/dc_flash.bin"),
        ("naomi.zip", "dc/naomi.zip"),
        ("awbios.zip", "dc/awbios.zip"),
        ("neogeo.zip", "neogeo.zip"),
        ("BIOS_CD_U.BIN", "bios_CD_U.bin"),
        ("SCPH5501.BIN", "scph5501.bin"),
        ("gba_bios.bin", "gba_bios.bin"),
        ("Some Other Firmware (v2).rom", "Some Other Firmware (v2).rom"),
    ] {
        assert_eq!(place(romm), Some(PathBuf::from(here)), "{romm}");
    }
}

/// RomM may have a Sega CD BIOS under its dump name and under the player's name: whichever it lists first, the one of the
/// right size is the one on the card. A short file under the dump name used to take the place and keep the real one out.
#[test]
fn a_sega_cd_bios_of_a_wrong_size_never_takes_the_real_ones_place() {
    let (dump, known) = ("us_scd1_9210.bin", "bios_CD_U.bin");
    let (good, short) = (vec![7u8; 131_072], vec![1u8; 1000]);
    // A right file of each name: the known name's is taken.
    let other = vec![8u8; 131_072];
    for (dump_bytes, known_bytes, wins) in [(&short, &good, &good), (&good, &short, &good), (&other, &good, &good)] {
        for dump_first in [true, false] {
            let d = TestDir::new("romm-bios-alias");
            let bios = d.join("roms/bios");
            let mut files = vec![(1, 5, dump, dump_bytes.clone()), (2, 5, known, known_bytes.clone())];
            if !dump_first {
                files.reverse();
            }
            run(&romm_with(&files), &d, None, &[bios.clone()]).unwrap();
            assert!(std::fs::read(bios.join(known)).unwrap() == *wins, "{} and {} bytes, dump name first: {dump_first}", dump_bytes.len(), known_bytes.len());
        }
    }
    // Only the short one there at first: the real one still comes with a later run, under either name.
    for (name, bytes) in [(known, &good), (dump, &good)] {
        let d = TestDir::new("romm-bios-alias-later");
        let bios = d.join("roms/bios");
        run(&romm_with(&[(1, 5, dump, short.clone())]), &d, None, &[bios.clone()]).unwrap();
        assert!(!bios.join(known).exists(), "a short file is not the BIOS");
        run(&romm_with(&[(2, 5, name, bytes.clone())]), &d, None, &[bios.clone()]).unwrap();
        assert!(std::fs::read(bios.join(known)).unwrap() == good, "{name} comes later");
    }
}

#[test]
fn a_pairing_without_firmware_access_is_told_to_pair_again_and_asked_no_more() {
    let d = TestDir::new("romm-bios-403");
    let bios = d.join("roms/bios");
    let m = Mock::new(vec![("/api/platforms".into(), 200, PLATFORMS.as_bytes().to_vec()), ("/api/firmware".into(), 403, br#"{"detail":"Forbidden"}"#.to_vec())]);
    let r = run(&m, &d, None, &[bios.clone()]);
    assert_eq!(r, Err(Failure::NoAccess));
    assert_eq!(words(&r), [REFUSED]);
    assert!(state(&d).refused, "kept for the page");
    assert!(!bios.exists(), "nothing written");
    // A game's first download asks nothing while it is refused.
    let before = m.asked("/");
    assert!(after_first_download(&Plain::new(), &m.server, TOKEN, &d, &systems(&d), "gba", &[bios.clone()], &AtomicBool::new(false)).is_none());
    assert_eq!(m.asked("/"), before);
    // A new pairing asks again.
    crate::romm::save_account(&d, &crate::romm::Account { server: m.server.clone(), ..Default::default() }, TOKEN).unwrap();
    assert!(!state(&d).refused);
}

#[test]
fn a_game_s_first_download_brings_only_its_system_s_bios_once() {
    let d = TestDir::new("romm-bios-first");
    let bios = d.join("roms/bios");
    let m = romm_with(&[(1, 1, "scph5501.bin", vec![1; 512]), (2, 2, "gba_bios.bin", vec![2; 64])]);
    let r = after_first_download(&Plain::new(), &m.server, TOKEN, &d, &systems(&d), "psx", &[bios.clone()], &AtomicBool::new(false));
    assert_eq!(r.map(|r| r.map(|r| r.downloaded)), Some(Ok(vec![PathBuf::from("scph5501.bin")])));
    assert_eq!(files_under(&bios), ["scph5501.bin"], "the Game Boy Advance's waits for its own first game");
    let before = m.asked("/");
    assert!(after_first_download(&Plain::new(), &m.server, TOKEN, &d, &systems(&d), "psx", &[bios.clone()], &AtomicBool::new(false)).is_none(), "once per system");
    assert_eq!(m.asked("/"), before);
    assert!(after_first_download(&Plain::new(), &m.server, TOKEN, &d, &systems(&d), "gba", &[bios.clone()], &AtomicBool::new(false)).is_some());
    assert_eq!(files_under(&bios), ["gba_bios.bin", "scph5501.bin"]);
}

#[test]
fn offline_or_a_server_without_bios_leaves_the_card_as_it_was() {
    let d = TestDir::new("romm-bios-offline");
    let bios = d.join("roms/bios");
    let gone = Mock::new(Vec::new());
    let server = gone.server.clone();
    drop(gone);
    std::thread::sleep(std::time::Duration::from_millis(50));
    let sys = systems(&d);
    let r = after_first_download(&Plain::new(), &server, TOKEN, &d, &sys, "psx", &[bios.clone()], &AtomicBool::new(false));
    assert_eq!(r, Some(Err(Failure::Unreachable)));
    assert!(state(&d).checked.is_empty(), "asked again next time");
    assert_eq!(words(&r.unwrap())[0], Failure::Unreachable.words());
    let none = romm_with(&[]);
    assert_eq!(words(&run(&none, &d, None, &[bios.clone()])), ["RomM has no BIOS files for the systems this Pocket plays."]);
    let without_firmware = Mock::new(vec![("/api/platforms".into(), 200, PLATFORMS.as_bytes().to_vec())]);
    assert_eq!(words(&run(&without_firmware, &d, None, &[bios.clone()])), ["RomM has no BIOS files for the systems this Pocket plays."], "a server without the route");
    assert!(!bios.exists());
}

#[test]
fn a_download_that_comes_out_wrong_leaves_nothing_behind() {
    let d = TestDir::new("romm-bios-wrong");
    let bios = d.join("roms/bios");
    // RomM says one MD5, sends other bytes of the same size; another file's content is gone on RomM's disk.
    let list = format!("[{},{}]", fw(1, 1, "scph5501.bin", &[1; 512]), fw(2, 2, "gba_bios.bin", &[2; 64]));
    let m = Mock::new(vec![
        ("/api/platforms".into(), 200, PLATFORMS.as_bytes().to_vec()),
        ("/api/firmware".into(), 200, list.into_bytes()),
        ("/api/firmware/1/content/scph5501.bin".into(), 200, vec![7; 512]),
    ]);
    let r = run(&m, &d, None, &[bios.clone()]).unwrap();
    assert_eq!((r.downloaded.len(), r.failed), (0, 2));
    assert_eq!(files_under(&d.join("roms")), Vec::<String>::new(), "no file, no part");
    assert_eq!(words(&Ok(r)), ["2 BIOS files couldn't be downloaded. Try again later."]);
}
