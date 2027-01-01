//! The page's whole way with a card and a network of its own: the real installer, small packages signed by a throwaway key.

use super::*;
use base64::Engine as _;
use ed25519_dalek::{Signer, SigningKey};
use pocket_ui::addons::catalog::Version;
use pocket_ui::addons::install::TRIAL;
use pocket_ui::addons::proof::FILES;
use pocket_ui::addons::transport::{Address, Body, Head};
use pocket_ui::signed_data::sha256_hex;
use serde_json::{json, Value};
use std::cell::RefCell;

fn signer() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

fn sign(raw: &[u8]) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.encode(signer().sign(raw).to_bytes()).into_bytes()
}

/// A release: the list, its signature and the package.
struct Release {
    raw: Vec<u8>,
    sig: Vec<u8>,
    file: String,
    package: Vec<u8>,
}

fn release(version: &str, serial: u64) -> Release {
    release_for(version, serial, &["baseos"])
}

/// [`release`] with a package made for these systems.
fn release_for(version: &str, serial: u64, hosts: &[&str]) -> Release {
    let files: Vec<(&str, Vec<u8>)> = FILES.iter().map(|name| (*name, format!("{name} of {version}\n").repeat(400).into_bytes())).collect();
    let mut manifest: Value = serde_json::from_slice(include_bytes!("../tests/fixtures/addons/manifest.json")).unwrap();
    (manifest["version"], manifest["hosts"]) = (json!(version), json!(hosts));
    for (at, (_, bytes)) in files.iter().enumerate() {
        (manifest["files"][at]["size"], manifest["files"][at]["sha256"]) = (json!(bytes.len()), json!(sha256_hex(bytes)));
    }
    let manifest = serde_json::to_vec(&manifest).unwrap();
    let sig = sign(&manifest);
    let mut all: Vec<(&str, &[u8])> = vec![("manifest.json", &manifest), ("manifest.sig", &sig)];
    all.extend(files.iter().map(|(name, bytes)| (*name, &bytes[..])));
    let package = tar_gz(&all);
    let mut list: Value = serde_json::from_slice(include_bytes!("../tests/fixtures/addons/addons.json")).unwrap();
    list["serial"] = json!(serial);
    list["addons"][0]["version"] = json!(version);
    let p = &mut list["addons"][0]["packages"][0];
    p["hosts"] = json!(hosts);
    (p["size"], p["sha256"], p["manifest_sha256"]) = (json!(package.len()), json!(sha256_hex(&package)), json!(sha256_hex(&manifest)));
    p["payload"] = json!(files.iter().map(|f| f.1.len()).sum::<usize>());
    let raw = serde_json::to_vec(&list).unwrap();
    let sig = sign(&raw);
    let file = SignedList::read(&raw, &sig, &signer().verifying_key().to_bytes()).unwrap().list.packages[0].file_name();
    Release { raw, sig, file, package }
}

fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, bytes) in files {
        let mut h = [0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        h[100..124].copy_from_slice(b"0000644\x000000000\x000000000\0");
        h[124..136].copy_from_slice(format!("{:011o}\0", bytes.len()).as_bytes());
        h[136..148].copy_from_slice(b"00000000000\0");
        h[148..156].fill(b' ');
        h[156] = b'0';
        h[257..265].copy_from_slice(b"ustar\x0000");
        h[329..345].copy_from_slice(b"0000000\x000000000\0");
        let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend(h);
        tar.extend_from_slice(bytes);
        tar.resize(tar.len().next_multiple_of(512), 0);
    }
    tar.resize((tar.len() + 1024).next_multiple_of(10 << 10), 0);
    let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    out.extend(miniz_oxide::deflate::compress_to_vec(&tar, 6));
    out.extend(crc32fast::hash(&tar).to_le_bytes());
    out.extend((tar.len() as u32).to_le_bytes());
    out
}

/// GitHub with one release, which can break off after some bytes. Writes down what it was asked, and from which byte on.
struct Net {
    release: Release,
    breaks_at: Cell<Option<usize>>,
    asked: RefCell<Vec<(String, u64)>>,
}

struct Sent(Vec<u8>, usize, Option<usize>);

impl Body for Sent {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
        let end = self.2.unwrap_or(self.0.len()).min(self.0.len());
        if self.1 >= end {
            return if self.2.is_some() { Err(Failure::Broke) } else { Ok(0) };
        }
        let n = buf.len().min(end - self.1);
        buf[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
        self.1 += n;
        Ok(n)
    }
}

impl transport::Wire for Net {
    fn ask<'a>(&'a self, address: &Address, from: u64, _: &'a AtomicBool) -> Result<(Head, Box<dyn Body + 'a>), Failure> {
        let name = address.as_str().rsplit('/').next().unwrap().to_string();
        self.asked.borrow_mut().push((name.clone(), from));
        let r = &self.release;
        let (bytes, breaks) = match name.as_str() {
            "addons.json" => (&r.raw, None),
            "addons.json.sig" => (&r.sig, None),
            n if n == r.file => (&r.package, self.breaks_at.get()),
            _ => return Err(Failure::Missing),
        };
        let rest = bytes[from as usize..].to_vec();
        let range = (from > 0).then(|| format!("bytes {from}-{}/{}", bytes.len() - 1, bytes.len()));
        Ok((Head { status: if from > 0 { 206 } else { 200 }, length: Some(rest.len() as u64), range, location: None }, Box::new(Sent(rest, 0, breaks))))
    }
}

/// A handheld: its data folder, the folder a player puts files in, and the page.
struct Pocket {
    data: tempfile::TempDir,
    place: tempfile::TempDir,
    net: Net,
    online: bool,
    /// The name the system goes by in a package.
    host: &'static str,
    ui: AddonsUi,
    told: RefCell<Vec<Doing>>,
}

impl Pocket {
    fn new(release: Release, online: bool) -> Pocket {
        Pocket::on("baseos", release, online)
    }

    fn on(host: &'static str, release: Release, online: bool) -> Pocket {
        let net = Net { release, breaks_at: Cell::new(None), asked: RefCell::default() };
        let mut p = Pocket { data: tempfile::tempdir().unwrap(), place: tempfile::tempdir().unwrap(), net, online, host, ui: AddonsUi::default(), told: RefCell::default() };
        p.work(None);
        p
    }

    fn here<'a>(data: &'a Path, host: &'a str) -> Here<'a> {
        Here::for_test(data, Path::new("/bin/true"), signer().verifying_key().to_bytes(), "1.1.0", host, |_| Ok(()))
    }

    fn work(&mut self, job: Option<Row>) {
        let stop = AtomicBool::new(false);
        let bench = Bench {
            here: Pocket::here(self.data.path(), self.host),
            key: signer().verifying_key().to_bytes(),
            places: vec![self.place.path().to_path_buf()],
            wire: &self.net,
            online: self.online,
            stop: &stop,
            tell: &|doing| self.told.borrow_mut().push(doing),
        };
        let repair = matches!(self.ui.now, Now::Repair);
        let Event::Done { seen, said, offer, list } = bench.work(job, repair, self.ui.list.as_ref()) else { panic!() };
        self.ui.done(seen, said, offer, list);
    }

    /// Presses A on the row with this label and does what it asks for.
    fn choose(&mut self, label: &str) {
        let rows = self.ui.rows(false);
        let at = rows.iter().position(|r| self.ui.label(*r) == label).unwrap_or_else(|| panic!("no {label}: {rows:?}"));
        while self.ui.row != at {
            self.ui.press(Button::Down, false);
        }
        match self.ui.press(CONFIRM, false) {
            Press::Go(row) => self.work(Some(row)),
            Press::Nothing => {}
            other => panic!("{other:?}"),
        }
    }

    fn labels(&self) -> Vec<String> {
        self.ui.rows(false).into_iter().map(|r| self.ui.label(r)).collect()
    }

    fn on_card(&self) {
        let r = &self.net.release;
        for (name, bytes) in [("addons.json", &r.raw), ("addons.json.sig", &r.sig), (r.file.as_str(), &r.package)] {
            std::fs::write(self.place.path().join(name), bytes).unwrap();
        }
    }

    fn version(&self) -> Option<String> {
        match &self.ui.now {
            Now::Own(own) => own.version.map(|v| v.to_string()),
            _ => None,
        }
    }

    fn says(&self) -> String {
        self.ui.words(false).0
    }
}

#[test]
fn without_a_network_and_without_files_the_page_says_what_to_do() {
    let mut p = Pocket::new(release("1.0.0", 7), false);
    assert_eq!((p.labels(), p.ui.tile()), (vec!["Install".to_string()], Some(false)));
    assert!(!p.data.path().join("addons").exists(), "looking makes nothing");
    p.choose("Install");
    assert_eq!((p.says().as_str(), p.labels()), (NEEDS_WIFI, vec!["Install".into(), "Wi-Fi".into()]));
    assert!(p.net.asked.borrow().is_empty() && p.ui.tile() == Some(false));
}

#[test]
fn files_on_the_card_are_found_and_installed_without_a_network() {
    let mut p = Pocket::new(release("1.0.0", 7), false);
    p.on_card();
    p.work(None);
    assert_eq!(p.says(), "Found on your card: version 1.0.0. No network needed.");
    p.choose("Install");
    assert_eq!((p.version().as_deref(), p.says().as_str(), p.ui.tile()), (Some("1.0.0"), NEW, Some(true)));
    assert_eq!(p.labels(), ["Open", "Check for updates", "Remove"]);
    assert!(p.place.path().join(&p.net.release.file).exists(), "the player's file stays");
    // After a restart it is all there, still without a network.
    p.ui = AddonsUi::default();
    p.work(None);
    assert_eq!((p.version().as_deref(), p.says().as_str()), (Some("1.0.0"), "Your films in Roms/Videos and your albums in Roms/Music."));
}

#[test]
fn a_download_that_broke_goes_on_where_it_was() {
    let mut p = Pocket::new(release("1.0.0", 7), true);
    let half = p.net.release.package.len() / 2;
    p.net.breaks_at.set(Some(half));
    p.choose("Install");
    assert_eq!((p.says().as_str(), p.ui.tile()), ("The connection broke. Install goes on where it stopped.", Some(false)));
    assert_eq!(p.ui.now, Now::Nothing);
    p.net.breaks_at.set(None);
    p.told.borrow_mut().clear();
    p.choose("Install");
    assert_eq!((p.version().as_deref(), p.ui.tile()), (Some("1.0.0"), Some(true)));
    let last = p.net.asked.borrow().last().cloned().unwrap();
    assert!(last.0 == p.net.release.file && last.1 > 0, "it began anew: {last:?}");
    assert!(matches!(p.told.borrow()[..], [.., Doing::Loading(done, all), Doing::Installing] if done == all && all == p.net.release.package.len() as u64), "{:?}", p.told.borrow());
}

/// Incomplete files on the card are no dead end while there is a network.
#[test]
fn a_damaged_file_on_the_card_leaves_the_network() {
    let mut p = Pocket::new(release("1.0.0", 7), false);
    p.on_card();
    let mut bytes = p.net.release.package.clone();
    bytes[40] ^= 1;
    std::fs::write(p.place.path().join(&p.net.release.file), bytes).unwrap();
    p.choose("Install");
    assert_eq!((p.says().as_str(), p.ui.now.clone()), (DAMAGED, Now::Nothing));
    p.online = true;
    p.choose("Install");
    assert_eq!(p.version().as_deref(), Some("1.0.0"));
}

#[test]
fn an_update_is_offered_after_a_look_and_the_way_back_only_after_crashes() {
    let mut p = Pocket::new(release("1.0.0", 7), true);
    p.choose("Install");
    p.choose("Check for updates");
    assert_eq!(p.says(), "You have the newest version.");
    assert_eq!(p.ui.rows(false)[p.ui.row], Row::Check, "the selection stays where it was");
    let session = Pocket::here(p.data.path(), p.host).start().unwrap();
    assert!(Pocket::here(p.data.path(), p.host).confirm(&session, TRIAL).unwrap());
    p.net.release = release("1.0.1", 8);
    p.choose("Check for updates");
    assert!(p.says().starts_with("New: version 1.0.1, "), "{}", p.says());
    assert_eq!((p.version().as_deref(), p.labels()), (Some("1.0.0"), vec!["Open".into(), "Update to 1.0.1".into(), "Remove".into()]));
    assert_eq!(p.ui.row, 1, "the update is what A does now");
    p.choose("Update to 1.0.1");
    assert_eq!((p.version().as_deref(), p.labels()), (Some("1.0.1"), vec!["Open".into(), "Check for updates".into(), "Remove".into()]));
    assert!(p.ui.rows(true).contains(&Row::GoBack));
    p.work(Some(Row::GoBack));
    assert_eq!(p.version().as_deref(), Some("1.0.0"));
    assert!(!p.ui.rows(true).contains(&Row::GoBack), "there is nothing before it");
}

#[test]
fn removing_asks_once_more_and_names_what_stays() {
    let mut p = Pocket::new(release("1.0.0", 7), true);
    p.choose("Install");
    let strange = p.data.path().join("addons/pocket-media/holiday.jpg");
    std::fs::write(&strange, b"mine").unwrap();
    p.choose("Remove");
    assert_eq!((p.says().as_str(), p.version().is_some()), (REMOVE_ASK, true));
    assert_eq!(p.ui.press(CANCEL, false), Press::Nothing, "B only takes the question back");
    assert!(!p.ui.armed);
    p.choose("Remove");
    p.choose("Remove");
    assert_eq!(p.says(), "Pocket Media is removed. 1 file we don't recognise was left in addons/pocket-media.");
    assert_eq!((p.ui.tile(), p.labels()), (Some(false), vec!["Install".to_string()]));
    assert_eq!(std::fs::read(strange).unwrap(), b"mine");
}

/// Each system takes a package that names it, by the name it goes by there; where the one there is doesn't, the page
/// says so and nothing is downloaded.
#[test]
#[cfg(all(target_os = "linux", feature = "brick"))]
fn each_system_installs_only_a_package_that_names_it() {
    const NOT_YET: &str = "Pocket Media can't play on this device yet.";
    crate::hosts::check_hosts(|case| {
        use pocket_ui::addons::loader::this_host;
        let host = this_host();
        // The package that is out names BaseOS only; PaperPlaneOS goes by that name too.
        let mut old = Pocket::on(host, release("1.0.0", 7), true);
        old.choose("Install");
        assert_eq!(old.version().is_some(), matches!(case, "baseos" | "paperplane"), "{case}: {}", old.says());
        if old.version().is_none() {
            assert_eq!((old.says().as_str(), old.labels()), (NOT_YET, vec!["Install".to_string()]), "{case}");
            assert!(old.net.asked.borrow().iter().all(|(name, _)| *name != old.net.release.file), "{case}: downloaded");
            // Nor is that package on the card announced as one to install.
            let mut card = Pocket::on(host, release("1.0.0", 7), false);
            card.on_card();
            card.work(None);
            assert!(!card.says().starts_with("Found on your card"), "{case}: {}", card.says());
            card.choose("Install");
            assert_eq!(card.says(), NOT_YET, "{case}: without a network");
        }
        let mut new = Pocket::on(host, release_for("1.0.0", 8, &["baseos", "brick"]), true);
        new.choose("Install");
        assert_eq!(new.version().is_some(), !host.is_empty(), "{case}: {}", new.says());
    });
}

/// PaperPlaneOS updates pocket-ui itself: no row of the page leads to an Updates page there.
#[test]
#[cfg(all(target_os = "linux", feature = "brick"))]
fn no_row_leads_to_a_page_the_system_does_not_have() {
    crate::hosts::check_hosts(|case| {
        let ui = AddonsUi { now: Now::Nothing, said: Some(said(&Fail::Unfit(Unfit::App))), ..Default::default() };
        assert!(!ui.words(false).0.is_empty());
        let want = if case == "paperplane" { vec![Row::Install] } else { vec![Row::Install, Row::Updates] };
        assert_eq!(ui.rows(false), want, "{case}");
    });
}

/// The page never stands there without a word, and always with something to press or a word on what is going on.
#[test]
fn every_state_has_words_and_a_way_on() {
    let own = Own { version: Some(Version(1, 0, 0)), size: 9, sha256: "a".repeat(64), failed: false, blocked: false, before: true };
    let states = [Now::Unread, Now::Nothing, Now::Repair, Now::Unfinished, Now::Own(own.clone()), Now::Own(Own { version: None, ..own.clone() }), Now::Own(Own { blocked: true, ..own.clone() }), Now::Own(Own { failed: true, ..own })];
    for now in states {
        let mut ui = AddonsUi { now, ..Default::default() };
        let rows = ui.rows(true);
        assert!(!rows.is_empty() && !ui.fact().is_empty(), "{:?}", ui.now);
        for at in 0..rows.len() {
            ui.row = at;
            assert!(!ui.words(true).0.is_empty(), "{:?} on {:?}", ui.now, rows[at]);
            assert!(!ui.label(rows[at]).is_empty());
        }
        assert_eq!(rows.contains(&Row::Open), matches!(&ui.now, Now::Own(own) if !own.blocked && !own.broken()), "{:?}", ui.now);
    }
    for doing in [Doing::Looking, Doing::Asking, Doing::Loading(1, 2), Doing::Installing, Doing::GoingBack, Doing::Removing] {
        let mut ui = AddonsUi { doing: Some((doing, Instant::now())), ..Default::default() };
        assert!(!ui.words(false).0.is_empty() && ui.busy_since().is_some());
        // B is named and does something in every state: it stops what takes long, and else leaves the page.
        let (b, word) = if matches!(doing, Doing::Asking | Doing::Loading(..) | Doing::Installing) { (Press::Stop, "Stop") } else { (Press::Close, "Back") };
        assert_eq!((ui.press(CONFIRM, false), ui.press(CANCEL, false), ui.hints(true)), (Press::Nothing, b, &[("B", word)][..]), "{doing:?}");
    }
}

/// What stands in the way leads to the page that puts it right, and those rows are really there.
#[test]
fn a_fault_that_can_be_put_right_leads_there() {
    for (why, row, name) in [
        (Fail::NoSpace { need: 9, free: Some(1) }, Row::Storage, "Storage"),
        (Fail::Full, Row::Storage, "Storage"),
        (Fail::Unfit(Unfit::App), Row::Updates, "Updates"),
        (Fail::Download(Failure::Certificate), Row::Time, "Time"),
        (Fail::Download(Failure::Unreachable), Row::Wifi, "Wi-Fi"),
    ] {
        let ui = AddonsUi { now: Now::Nothing, said: Some(said(&why)), ..Default::default() };
        assert_eq!(ui.rows(false), [Row::Install, row], "{why:?}");
        assert_eq!((ui.label(row).as_str(), super::super::SETTINGS[super::super::settings_row(name)].0), (name, name));
    }
}
