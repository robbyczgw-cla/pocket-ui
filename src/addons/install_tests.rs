//! The whole way of an add-on on a card, with the real loader and small packages signed by the tests' own key. Only the clip
//! isn't played here: a version whose engine says "broken" fails, as `tests/pocket_media_install.rs` shows with real workers.

use super::super::remove::{NotRemoved, Removed};
use super::super::state::State;
use super::super::testkit::{changed, key, sign, LIST, MANIFEST};
use super::super::transport::{copy_from_card, Part};
use super::*;
use crate::durable::sim::{self, Fault, Loss, Op};
use crate::pocket_media_worker::selftest::{Report, Wrong};
use crate::testutil::TestDir;
use crate::untar::package::testkit::{gz, tar};
use serde_json::json;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;

const PROGRAM: &str = "/bin/true";

/// A signed version, its package and a list that offers it.
#[derive(Clone)]
struct Offer {
    list: SignedList,
    package: Vec<u8>,
    sha256: String,
    folder: String,
    files: Vec<(&'static str, Vec<u8>)>,
}

fn content(name: &str, version: &str) -> Vec<u8> {
    format!("{name} of {version}\n").repeat(40).into_bytes()
}

fn offer(version: &str, serial: u64) -> Offer {
    offer_with(version, serial, &[], |_| {})
}

fn offer_with(version: &str, serial: u64, blocked: &[String], change: impl FnOnce(&mut Vec<(&'static str, Vec<u8>)>)) -> Offer {
    let mut files: Vec<_> = FILES.iter().map(|name| (*name, content(name, version))).collect();
    change(&mut files);
    let manifest = changed(MANIFEST, |d| {
        d["version"] = json!(version);
        for (at, (_, bytes)) in files.iter().enumerate() {
            d["files"][at]["size"] = json!(bytes.len());
            d["files"][at]["sha256"] = json!(sha256_hex(bytes));
        }
    });
    let sig = sign(&manifest);
    let mut all: Vec<(&str, &[u8])> = vec![(MANIFEST_FILE, &manifest), (SIGNATURE_FILE, &sig)];
    all.extend(files.iter().map(|(name, bytes)| (*name, &bytes[..])));
    let package = gz(&tar(&all));
    let sha256 = sha256_hex(&manifest);
    let list = list(serial, version, blocked, &package, &sha256, files.iter().map(|f| f.1.len()).sum());
    Offer { list, package, folder: format!("{version}-{}", &sha256[..16]), sha256, files }
}

fn list(serial: u64, version: &str, blocked: &[String], package: &[u8], manifest: &str, payload: usize) -> SignedList {
    let raw = changed(LIST, |d| {
        d["serial"] = json!(serial);
        let mut all: Vec<String> = serde_json::from_value(d["revoked"].clone()).unwrap();
        all.extend_from_slice(blocked);
        d["revoked"] = json!(all);
        d["addons"][0]["version"] = json!(version);
        let p = &mut d["addons"][0]["packages"][0];
        (p["size"], p["sha256"]) = (json!(package.len()), json!(sha256_hex(package)));
        (p["payload"], p["manifest_sha256"]) = (json!(payload), json!(manifest));
    });
    SignedList::read(&raw, &sign(&raw), &key()).unwrap()
}

fn play(engine: &Engine) -> Result<(), Failed> {
    let mut bytes = Vec::new();
    let fd = std::os::fd::AsRawFd::as_raw_fd(&engine.self_test().engine.as_fd());
    File::open(format!("/proc/self/fd/{fd}")).unwrap().read_to_end(&mut bytes).unwrap();
    if bytes.starts_with(b"broken") { Err(Failed::Result(Wrong::Silence, Report::default())) } else { Ok(()) }
}

fn here(data: &Path) -> Here<'_> {
    let mut here = Here::for_test(data, Path::new(PROGRAM), key(), "1.1.0", "baseos", play);
    here.room = |_, _| Some(some_room());
    here
}

fn some_room() -> Reservation {
    crate::web::files::reserve_with_free(Some(u64::MAX), 0, 0).unwrap()
}

/// Puts the package on the "card" beside the data folder and installs it from there, as the page does with files on the card.
fn try_install(data: &Path, offer: &Offer) -> Result<Installed, Fail> {
    install_as(&here(data), offer, false)
}

fn install_as(here: &Here, offer: &Offer, repair: bool) -> Result<Installed, Fail> {
    let place = TestDir::new("offer");
    let package = &offer.list.list.packages[0];
    std::fs::write(place.join(package.file_name()), &offer.package).unwrap();
    let stop = AtomicBool::new(false);
    here.install(&offer.list, repair, &mut |p, folder| copy_from_card(p, &[place.to_path_buf()], folder, &stop, &|_| {}), &stop)
}

fn install(data: &Path, offer: &Offer) {
    assert_eq!(try_install(data, offer).unwrap(), Installed::New);
}

fn confirm(data: &Path) {
    let session = here(data).start().unwrap();
    assert!(here(data).confirm(&session, TRIAL).unwrap());
}

/// The version that starts.
fn runs(data: &Path) -> Option<String> {
    match here(data).start() {
        Ok(session) => Some(session.version().to_string()),
        Err(Fail::NotInstalled) => None,
        Err(e) => panic!("{e:?}"),
    }
}

fn state(data: &Path) -> State {
    Addons::open_with(data, &key()).unwrap().unwrap().view().unwrap().state
}

fn addons(data: &Path) -> PathBuf {
    data.join("addons")
}

fn generation(data: &Path, offer: &Offer) -> PathBuf {
    addons(data).join(POCKET_MEDIA).join(&offer.folder)
}

/// Every file below, with its bytes.
fn files(at: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    for entry in std::fs::read_dir(at).into_iter().flatten().flatten() {
        let name = entry.file_name().into_string().unwrap();
        if entry.file_type().unwrap().is_dir() {
            out.extend(files(&entry.path()).into_iter().map(|(inner, bytes)| (format!("{name}/{inner}"), bytes)));
        } else {
            out.insert(name, std::fs::read(entry.path()).unwrap_or_default());
        }
    }
    out
}

fn is_whole(data: &Path, offer: &Offer) -> bool {
    let there = files(&generation(data, offer));
    there.len() == FILES.len() + 2 && offer.files.iter().all(|(name, bytes)| there.get(*name) == Some(bytes))
}

/// The files that may not stay after the add-on is removed: all but the lock, the two places and whole lists.
fn strangers(data: &Path) -> Vec<String> {
    let all = files(&addons(data));
    let list = |f: &str| f.starts_with("channel/") && f.rsplit_once('.').is_some_and(|(stem, _)| ["json", "sig"].iter().all(|e| all.contains_key(&format!("{stem}.{e}"))));
    all.keys().filter(|f| !["lock", "state-a.json", "state-b.json"].contains(&f.as_str()) && !list(f)).cloned().collect()
}

fn only_the_memory_is_left(data: &Path) -> bool {
    strangers(data).is_empty()
}

fn damage(at: &Path) {
    let mut bytes = std::fs::read(at).unwrap();
    bytes[10] ^= 1;
    std::fs::write(at, bytes).unwrap();
}

#[test]
fn a_new_version_is_installed_whole_and_starts() {
    let d = TestDir::new("addon-new");
    let big: Vec<u8> = (0..2_500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8).collect();
    let a = offer_with("1.0.0", 7, &[], |files| files[7].1 = big);
    assert!(matches!(here(&d).start(), Err(Fail::NotInstalled)));
    assert!(!addons(&d).exists(), "asking makes nothing");
    install(&d, &a);
    assert!(is_whole(&d, &a));
    assert_eq!(runs(&d), Some(a.sha256.clone()));
    let state = state(&d);
    assert_eq!((state.active, state.good, state.staging), (Some(a.sha256.clone()), None, None));
    let left: Vec<String> = files(&addons(&d)).into_keys().filter(|f| f.starts_with("dl/") || f.contains(".new-") || f.contains(".part")).collect();
    assert!(left.is_empty(), "{left:?}");

    // Once more: everything is checked and nothing is written again.
    let before = std::fs::metadata(generation(&d, &a).join("pocketmedia.so")).unwrap();
    let nothing = &mut |_: &Package, _: &Path| panic!("it was fetched again");
    assert_eq!(here(&d).install(&a.list, false, nothing, &AtomicBool::new(false)).unwrap(), Installed::Already);
    let after = std::fs::metadata(generation(&d, &a).join("pocketmedia.so")).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!((before.ino(), before.mtime_nsec()), (after.ino(), after.mtime_nsec()));
}

/// Asking what there is counts as much as installing: an older list or a version it blocks has no way back after it.
#[test]
fn a_list_that_was_only_looked_at_is_remembered() {
    let d = TestDir::new("addon-look");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    assert_eq!(here(&d).there().unwrap(), There::Nothing);
    assert!(!addons(&d).exists(), "asking makes nothing");
    let offered = here(&d).look(&b.list).unwrap();
    assert_eq!((offered.version.to_string(), offered.manifest_sha256), ("1.0.1".into(), b.sha256.clone()));
    assert_eq!(here(&d).there().unwrap(), There::Nothing);
    assert!(matches!(try_install(&d, &a), Err(Fail::Refused(Refusal::Older))), "after a restart too");
    assert_eq!(runs(&d), None);

    install(&d, &b);
    let blocks = offer_with("1.0.2", 9, &[b.sha256.clone()], |_| {});
    here(&d).look(&blocks.list).unwrap();
    assert!(matches!(here(&d).start(), Err(Fail::Refused(Refusal::Blocked))));
    let There::Installed(own) = here(&d).there().unwrap() else { panic!() };
    assert!(own.blocked && !own.broken() && !own.before);
}

/// A card goes from a test build to the release. Both read lists of their own channel, and one card remembers both: what was
/// installed goes on, and the release's list has to be a newer one that blocks everything the other did.
#[test]
fn a_card_goes_from_a_test_build_to_the_release() {
    let d = TestDir::new("addon-beta");
    let app = |app: &'static str| {
        let mut here = Here::for_test(&d, Path::new(PROGRAM), key(), app, "baseos", play);
        here.room = |_, _| Some(some_room());
        here
    };
    let (beta, release) = (app("1.1.0-beta.1"), app("1.1.0"));
    let bad = "b".repeat(64);
    let a = offer_with("1.0.0", 7, &[bad.clone()], |_| {});
    assert_eq!(install_as(&beta, &a, false).unwrap(), Installed::New);
    // Without a network the release starts what the test build has installed.
    assert_eq!(release.start().unwrap().version(), a.sha256);

    let same_number = offer("1.0.1", 7);
    assert!(matches!(release.look(&same_number.list), Err(Fail::Refused(Refusal::Changed | Refusal::ForgetsBlocked))));
    let forgets = offer("1.0.1", 8);
    assert!(matches!(release.look(&forgets.list), Err(Fail::Refused(Refusal::ForgetsBlocked))));
    assert_eq!(release.start().unwrap().version(), a.sha256, "a refused list changes nothing");
    let newer = offer_with("1.0.1", 8, &[bad], |_| {});
    assert_eq!(install_as(&release, &newer, false).unwrap(), Installed::New);
    assert_eq!(release.start().unwrap().version(), newer.sha256);

    // An app from before add-ons gets none.
    assert!(matches!(app("1.0.2").look(&newer.list), Err(Fail::Unfit(Unfit::App))));
}

/// The page's words follow the pointer: what is there, whether it needs a repair, and whether there is a way back.
#[test]
fn what_is_there_says_what_can_be_done_with_it() {
    let d = TestDir::new("addon-there");
    let own = || match here(&d).there().unwrap() { There::Installed(own) => own, other => panic!("{other:?}") };
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&d, &a);
    let first = own();
    assert_eq!((first.version.map(|v| v.to_string()), first.sha256.clone()), (Some("1.0.0".into()), a.sha256.clone()));
    assert_eq!(first.size, a.files.iter().map(|f| f.1.len() as u64).sum::<u64>());
    assert!(!first.before && !first.blocked && !first.broken());
    confirm(&d);
    install(&d, &b);
    assert!(own().before, "on trial, with the one before still there");
    here(&d).go_back().unwrap();
    assert!(!own().before && own().sha256 == a.sha256);
    std::fs::remove_file(generation(&d, &a).join(MANIFEST_FILE)).unwrap();
    assert!(own().broken());
}

/// The table of the last good version: it is there until another one has really played.
#[test]
fn the_last_good_version_outlives_every_update_on_trial() {
    let d = TestDir::new("addon-trial");
    let (a, b, c) = (offer("1.0.0", 7), offer("1.0.1", 8), offer("1.0.2", 9));
    install(&d, &a);
    confirm(&d);
    let old_session = here(&d).start().unwrap();
    install(&d, &b);
    assert!(is_whole(&d, &a) && is_whole(&d, &b));
    // A session with the version before says nothing about this one, however long it plays on. Nor does a short one.
    assert!(!here(&d).confirm(&old_session, Duration::from_secs(60)).unwrap());
    assert!(!here(&d).confirm(&here(&d).start().unwrap(), Duration::from_secs(9)).unwrap());
    assert_eq!(state(&d).good, Some(a.sha256.clone()));

    install(&d, &c);
    assert!(is_whole(&d, &a) && !generation(&d, &b).exists() && is_whole(&d, &c));
    assert_eq!(state(&d).good, Some(a.sha256.clone()));
    assert_eq!(runs(&d), Some(c.sha256.clone()));
    confirm(&d);
    here(&d).tidy().unwrap();
    assert!(!generation(&d, &a).exists() && is_whole(&d, &c));
    assert_eq!(state(&d).good, Some(c.sha256.clone()));
    assert!(files(&addons(&d).join("channel")).keys().filter(|f| f.ends_with(".manifest")).count() == 1);
}

#[test]
fn a_version_that_fails_its_clip_never_becomes_active() {
    let d = TestDir::new("addon-fails");
    let (a, b) = (offer("1.0.0", 7), offer_with("1.0.1", 8, &[], |f| f[7].1 = b"broken engine".to_vec()));
    install(&d, &a);
    assert!(matches!(try_install(&d, &b), Err(Fail::SelfTest(_))));
    assert_eq!(runs(&d), Some(a.sha256.clone()));
    assert!(is_whole(&d, &a) && !generation(&d, &b).exists());
    assert_eq!(state(&d).bad, [b.sha256.clone()]);

    // A self test that couldn't even run is another matter: nothing is held against the version.
    let c = offer("1.0.2", 9);
    let mut here = here(&d);
    here.play = Box::new(|_| Err(Failed::Worker(WorkerError::Start(io::Error::from_raw_os_error(libc::ENOMEM)))));
    assert!(matches!(install_as(&here, &c, false), Err(Fail::NoSelfTest(_))));
    assert_eq!((runs(&d), state(&d).bad), (Some(a.sha256), vec![b.sha256]));
}

#[test]
fn a_version_that_breaks_later_makes_room_for_the_last_good_one() {
    let d = TestDir::new("addon-back");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&d, &a);
    confirm(&d);
    install(&d, &b);
    assert_eq!(here(&d).check_again().unwrap(), Checked::Fine);
    assert_eq!(runs(&d), Some(b.sha256.clone()), "a file was to blame, or nobody knows");

    let fails = |sha256: String| {
        let mut here = here(&d);
        here.play = Box::new(move |engine| {
            let (manifest, _) = read_proof(engine.self_test().proof.as_fd()).unwrap();
            if sha256.is_empty() || sha256_hex(&manifest) == sha256 { Err(Failed::Result(Wrong::Silence, Report::default())) } else { Ok(()) }
        });
        here
    };
    // The good one is broken as well: nothing changes, and nothing starts that is known to be broken.
    let kept = generation(&d, &a).join("pocketmedia.so");
    let engine = std::fs::read(&kept).unwrap();
    damage(&kept);
    assert!(matches!(fails(b.sha256.clone()).check_again(), Err(Fail::Trouble(Trouble::Repair))));
    assert_eq!(state(&d).active, Some(b.sha256.clone()));
    assert!(matches!(here(&d).start(), Err(Fail::Trouble(Trouble::Repair))));

    std::fs::write(&kept, engine).unwrap();
    assert_eq!(fails(b.sha256.clone()).check_again().unwrap(), Checked::WentBack);
    assert_eq!(runs(&d), Some(a.sha256.clone()));
    assert_eq!(state(&d).bad, [b.sha256.clone()]);
    here(&d).tidy().unwrap();
    assert!(!generation(&d, &b).exists() && is_whole(&d, &a));
    assert!(matches!(fails(String::new()).check_again(), Err(Fail::Trouble(Trouble::Repair))), "there is no other one");
}

#[test]
fn the_player_can_go_back_while_a_version_is_on_trial() {
    let d = TestDir::new("addon-go-back");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&d, &a);
    assert!(matches!(here(&d).go_back(), Err(Fail::Trouble(Trouble::Repair))));
    confirm(&d);
    install(&d, &b);
    here(&d).go_back().unwrap();
    assert_eq!((runs(&d), state(&d).bad.len()), (Some(a.sha256), 0));
}

/// Signed by us is not enough: only exactly the version the pointer names is loaded.
#[test]
fn another_signed_version_in_the_active_ones_place_does_not_start() {
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    let (d, other) = (TestDir::new("addon-exchanged"), TestDir::new("addon-other"));
    install(&d, &b);
    install(&other, &a);
    let active = generation(&d, &b);
    let exchange = || {
        std::fs::remove_dir_all(&active).unwrap();
        sim::copy_tree(&generation(&other, &a), &active);
    };
    // Exchanged between the comparison and the loader's own look at the folder.
    let mut late = here(&d);
    late.load = Box::new(|_, known| {
        exchange();
        (here(&d).load)(&DirFd::open_root_no_follow(&active).unwrap(), known)
    });
    assert!(matches!(late.start(), Err(Fail::Trouble(Trouble::Repair))));
    // And before it.
    assert!(matches!(here(&d).start(), Err(Fail::Trouble(Trouble::Repair))));
    assert!(matches!(here(&d).check_again(), Err(Fail::Trouble(Trouble::Repair))));
    // Installing the version again repairs it.
    install(&d, &b);
    assert_eq!(runs(&d), Some(b.sha256));
}

#[test]
fn a_blocked_version_stops_at_once_and_an_older_list_is_refused() {
    let d = TestDir::new("addon-blocked");
    let a = offer("1.0.0", 7);
    install(&d, &a);
    let b = offer_with("1.0.1", 8, &[a.sha256.clone()], |_| {});
    let no_net = &mut |_: &Package, _: &Path| Err(Failure::Broke);
    assert!(matches!(here(&d).install(&b.list, false, no_net, &AtomicBool::new(false)), Err(Fail::Download(Failure::Broke))));
    assert!(matches!(here(&d).start(), Err(Fail::Refused(Refusal::Blocked))));
    assert!(matches!(try_install(&d, &a), Err(Fail::Refused(Refusal::Older))));
    install(&d, &b);
    assert_eq!(runs(&d), Some(b.sha256));
}

/// A list can come while a version on trial is playing. From then on that version gets no worker and never counts as good.
#[test]
fn a_version_blocked_while_it_plays_gets_no_worker_and_is_not_confirmed() {
    let d = TestDir::new("addon-blocked-playing");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    let c = offer_with("1.0.2", 9, &[b.sha256.clone()], |_| {});
    install(&d, &a);
    confirm(&d);
    install(&d, &b);
    let session = here(&d).start().unwrap();
    assert_eq!(session.version(), b.sha256);
    let media = File::open("/dev/null").unwrap();
    assert!(session.worker(Role::Play, &media).is_ok());

    let no_net = &mut |_: &Package, _: &Path| Err(Failure::Broke);
    assert!(matches!(here(&d).install(&c.list, false, no_net, &AtomicBool::new(false)), Err(Fail::Download(Failure::Broke))));
    let before = files(&addons(&d));
    for _ in 0..2 {
        assert!(matches!(session.worker(Role::Play, &media), Err(Fail::Refused(Refusal::Blocked))));
        assert!(matches!(here(&d).confirm(&session, TRIAL), Err(Fail::Refused(Refusal::Blocked))));
    }
    assert_eq!(files(&addons(&d)), before, "nothing was written");
    let now = state(&d);
    assert_eq!((now.good, now.removing), (Some(a.sha256.clone()), vec![]));
    here(&d).tidy().unwrap();
    assert!(is_whole(&d, &a));
    here(&d).go_back().unwrap();
    assert_eq!(runs(&d), Some(a.sha256.clone()));

    // The same for one that was good already.
    let session = here(&d).start().unwrap();
    let e = offer_with("1.0.3", 10, &[a.sha256.clone(), b.sha256.clone()], |_| {});
    assert!(here(&d).confirm(&session, TRIAL).unwrap());
    assert!(here(&d).install(&e.list, false, no_net, &AtomicBool::new(false)).is_err());
    assert!(matches!(session.worker(Role::Play, &media), Err(Fail::Refused(Refusal::Blocked))));
    assert!(matches!(here(&d).confirm(&session, TRIAL), Err(Fail::Refused(Refusal::Blocked))));
}

#[test]
fn a_package_that_is_not_the_lists_leaves_everything_as_it_was() {
    let d = TestDir::new("addon-damaged");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&d, &a);
    let repack = |change: &dyn Fn(&mut Vec<(String, Vec<u8>)>)| {
        let mut from = Unpacker::open(&b.package[..], 1 << 20).unwrap();
        let mut all = Vec::new();
        while let Some((name, size)) = from.next().unwrap() {
            let mut bytes = vec![0; size as usize];
            let mut at = 0;
            while at < bytes.len() {
                at += from.read(&mut bytes[at..]).unwrap();
            }
            all.push((name, bytes));
        }
        change(&mut all);
        let package = gz(&tar(&all.iter().map(|(n, b)| (n.as_str(), &b[..])).collect::<Vec<_>>()));
        let payload = b.files.iter().map(|f| f.1.len()).sum();
        Offer { list: list(8, "1.0.1", &[], &package, &b.sha256, payload), package, ..b.clone() }
    };
    let other = offer("1.0.2", 8);
    let wrong: [&dyn Fn(&mut Vec<(String, Vec<u8>)>); 7] = [
        &|all| all[9].1[3] ^= 1,
        &|all| all.swap(2, 3),
        &|all| all.push(("more".into(), b"x".to_vec())),
        &|all| { all.pop(); },
        &|all| all[1].1 = sign(b"something else"),
        &|all| all.swap(0, 1),
        &|all| { let raw = small(&mut Unpacker::open(tempfile(&other.package), 1 << 20).unwrap(), MANIFEST_FILE, 1 << 14).unwrap(); all[1].1 = sign(&raw); all[0].1 = raw; },
    ];
    for (at, change) in wrong.iter().enumerate() {
        let d2 = TestDir::new("addon-damaged-one");
        sim::copy_tree(&d, &d2);
        assert!(matches!(try_install(&d2, &repack(change)), Err(Fail::Damaged)), "{at}");
        assert_eq!(runs(&d2), Some(a.sha256.clone()), "{at}");
        assert!(files(&addons(&d2)).keys().all(|f| !f.contains(".new-")), "{at}: ours, so nothing of it stays");
    }
    install(&d, &repack(&|_| {}));
}

fn tempfile(bytes: &[u8]) -> File {
    use std::io::{Seek, Write};
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(bytes).unwrap();
    file.rewind().unwrap();
    file
}

/// What a card may hold at any moment of an update: the version before or the new one, whole. And the next try gets through,
/// unless the card shows one folder under two names, which only a computer can sort out.
#[test]
fn a_power_cut_anywhere_in_an_update_leaves_one_whole_version() {
    let start = TestDir::new("addon-cut");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&start, &a);
    confirm(&start);
    for fat in [false, true] {
        let (cuts, twins) = (Cell::new(0), Cell::new(0));
        sim::every_cut(&start, |c| c.fat = fat, |root| drop(try_install(root, &b)), |left, cut, loss| {
            let now = runs(left).expect("installed");
            assert!(now == a.sha256 || now == b.sha256);
            assert!(cut.is_some() || now == b.sha256, "installed, then gone: {loss:?}");
            assert!(is_whole(left, if now == a.sha256 { &a } else { &b }), "fat {fat}, step {cut:?}, {loss:?}");
            assert!(is_whole(left, &a), "the good one is touched only once another one has played");
            cuts.set(cuts.get() + 1);
            match try_install(left, &b) {
                Ok(_) => assert_eq!(runs(left), Some(b.sha256.clone())),
                Err(Fail::Trouble(Trouble::CheckCard)) => {
                    twins.set(twins.get() + 1);
                    assert_eq!(runs(left), Some(now), "the version before goes on");
                }
                Err(e) => panic!("fat {fat}, step {cut:?}, {loss:?}: {e:?}"),
            }
        });
        println!("fat {fat}: {} cards after a cut, {} with one folder under two names", cuts.get(), twins.get());
        assert!(cuts.get() > 200);
    }
}

#[test]
fn a_power_cut_in_the_first_installation_leaves_nothing_or_all_of_it() {
    let start = TestDir::new("addon-first-cut");
    let a = offer("1.0.0", 7);
    for fat in [false, true] {
        sim::every_cut(&start, |c| c.fat = fat, |root| drop(try_install(root, &a)), |left, cut, loss| {
            let repair = matches!(here(left).start(), Err(Fail::Trouble(Trouble::Repair)));
            assert!(!repair, "fat {fat}, step {cut:?}, {loss:?}");
            let now = runs(left);
            assert!(now.is_none() && cut.is_some() || now.is_some() && is_whole(left, &a), "fat {fat}, step {cut:?}, {loss:?}");
            match try_install(left, &a) {
                Ok(_) => assert_eq!(runs(left), Some(a.sha256.clone())),
                Err(Fail::Trouble(Trouble::CheckCard)) => {}
                Err(e) => panic!("fat {fat}, step {cut:?}, {loss:?}: {e:?}"),
            }
        });
    }
}

/// One error of the card at every step in turn, and a full card from every step on.
#[test]
fn an_error_of_the_card_anywhere_leaves_one_whole_version() {
    let start = TestDir::new("addon-eio");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&start, &a);
    confirm(&start);
    for (errno, forever) in [(libc::EIO, false), (libc::ENOSPC, true)] {
        for at in 0.. {
            let d = TestDir::new("addon-eio-one");
            sim::copy_tree(&start, &d);
            let seen = std::rc::Rc::new(Cell::new(0));
            let count = seen.clone();
            sim::insert(&d, |c| {
                c.fat = true;
                c.rule = Some(Box::new(move |_: Op, _: &str| {
                    let now = count.replace(count.get() + 1);
                    (now == at || forever && now > at).then_some(Fault::Errno(errno))
                }));
            });
            let result = try_install(&d, &b);
            let mut card = sim::eject();
            let reached = seen.get() > at;
            assert!(!forever || !reached || matches!(result, Err(Fail::Full) | Ok(_)), "step {at}: {result:?}");
            let now = runs(&d).unwrap();
            // After an error at the switch itself either may count, but it is there whole.
            assert!(now == b.sha256 || now == a.sha256 && result.is_err(), "step {at}: {result:?}");
            assert!(is_whole(&d, &a) && (now == a.sha256 || is_whole(&d, &b)), "step {at}: {result:?}");
            // And if the power goes right then.
            let left = TestDir::new("addon-eio-left");
            card.after(Loss::All, &left.join("card"));
            let after = runs(&left.join("card")).unwrap();
            assert!(after == b.sha256 || after == a.sha256 && result.is_err(), "step {at}: reported as installed, then gone");
            assert!(is_whole(&left.join("card"), &a));
            install(&d, &if now == b.sha256 { offer("1.0.3", 9) } else { b.clone() });
            if !reached {
                break;
            }
        }
    }
}

#[test]
fn a_card_that_can_not_tell_what_reached_it_gets_no_add_on() {
    let d = TestDir::new("addon-unsafe");
    sim::insert(&d, |c| (c.folders_sync, c.kernel) = (false, "4.9.191".into()));
    let result = try_install(&d, &offer("1.0.0", 7));
    sim::eject();
    assert!(matches!(result, Err(Fail::UnsafeCard)), "{result:?}");
    assert_eq!(runs(&d), None);
}

#[test]
fn removing_leaves_only_the_memory_of_the_channel() {
    let d = TestDir::new("addon-remove");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&d, &a);
    confirm(&d);
    install(&d, &b);
    let late = here(&d).start().unwrap();
    assert_eq!(here(&d).remove().unwrap(), Removed::default());
    assert!(only_the_memory_is_left(&d), "{:?}", files(&addons(&d)).keys());
    assert!(!here(&d).confirm(&late, TRIAL).unwrap(), "a late session doesn't bring it back");
    // Neither place may still know it.
    for place in ["state-a.json", "state-b.json"] {
        let d2 = TestDir::new("addon-remove-one");
        sim::copy_tree(&d, &d2);
        damage(&addons(&d2).join(place));
        assert_eq!(runs(&d2), None, "{place}");
    }
    assert!(matches!(try_install(&d, &a), Err(Fail::Refused(Refusal::Older))), "what was seen stays known");
    assert_eq!(here(&d).remove().unwrap(), Removed::default());
    install(&d, &b);
    assert_eq!(runs(&d), Some(b.sha256));
}

#[test]
fn a_power_cut_while_removing_leaves_it_whole_or_unable_to_start() {
    let start = TestDir::new("addon-remove-cut");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&start, &a);
    confirm(&start);
    install(&start, &b);
    for fat in [false, true] {
        sim::every_cut(&start, |c| c.fat = fat, |root| drop(here(root).remove()), |left, cut, loss| {
            let what = format!("fat {fat}, step {cut:?}, {loss:?}");
            match runs(left) {
                Some(now) => assert!(cut.is_some() && now == b.sha256 && is_whole(left, &b) && is_whole(left, &a), "{what}"),
                None => {}
            }
            let again = here(left).remove().unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert_eq!(runs(left), None, "{what}");
            // Half of an older list has nothing left to prove it. It is the only thing that can stay, and it is told.
            let strangers = strangers(left);
            assert_eq!((again.check_card, again.left), (false, strangers.len()), "{what}: {strangers:?}");
            assert!(strangers.len() <= 1 && strangers.iter().all(|f| f.starts_with("channel/7-")), "{what}: {strangers:?}");
        });
    }
}

/// Errors at each place of the pointer while removing: once, and for good.
#[test]
fn an_error_at_either_place_while_removing_deletes_nothing() {
    let start = TestDir::new("addon-remove-eio");
    let a = offer("1.0.0", 7);
    install(&start, &a);
    let first = {
        let d = TestDir::new("addon-remove-order");
        sim::copy_tree(&start, &d);
        let order = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = order.clone();
        sim::insert(&d, |c| c.rule = Some(Box::new(move |op, name| { if op == Op::Write { seen.borrow_mut().push(name.to_string()); } None })));
        here(&d).remove().unwrap();
        sim::eject();
        let order = order.borrow().clone();
        // The newer place is written again first, then the other one, then it.
        assert_eq!((order[0] == order[2], order[0] != order[1]), (true, true), "{order:?}");
        [order[1].clone(), order[2].clone()]
    };
    for (nth, place) in first.into_iter().enumerate() {
        for forever in [false, true] {
            let d = TestDir::new("addon-remove-eio-one");
            sim::copy_tree(&start, &d);
            let other = addons(&d).join(if place == "state-a.json" { "state-b.json" } else { "state-a.json" });
            let (bad, writes) = (place.clone(), Cell::new(0));
            // The newer place is written once more before anything else; that one works.
            let skip = if nth == 0 { 0 } else { 1 };
            let failed = std::rc::Rc::new(Cell::new(0));
            let count = failed.clone();
            sim::insert(&d, |c| c.rule = Some(Box::new(move |op, name| {
                if op != Op::Write || name != bad || writes.replace(writes.get() + 1) < skip || !forever && count.get() > 0 {
                    return None;
                }
                count.set(count.get() + 1);
                Some(Fault::Errno(libc::EIO))
            })));
            let before = std::fs::read(&other).unwrap();
            let result = here(&d).remove();
            sim::eject();
            let what = format!("place {nth}, forever {forever}");
            if !forever {
                assert_eq!((result.unwrap(), failed.get()), (Removed::default(), 1), "{what}");
                assert!(only_the_memory_is_left(&d), "{what}");
                continue;
            }
            assert_eq!(failed.get(), 3, "{what}: written again twice, then given up");
            assert!(is_whole(&d, &a), "{what}: nothing is deleted");
            match (nth, result) {
                (0, Err(NotRemoved::Nothing(_))) => assert_eq!(std::fs::read(&other).unwrap(), before, "{what}"),
                (1, Err(NotRemoved::Unfinished(_))) => assert_eq!(runs(&d), None, "{what}: it doesn't start any more"),
                (_, other) => panic!("{what}: {other:?}"),
            }
            assert_eq!(here(&d).remove().unwrap(), Removed::default(), "{what}");
            assert!(only_the_memory_is_left(&d), "{what}");
        }
    }
}

/// A known name in a known folder is no proof.
#[test]
fn foreign_files_stay_and_are_counted() {
    let a = offer("1.0.0", 7);
    let start = TestDir::new("addon-foreign");
    install(&start, &a);
    let short = &a.sha256[..16];
    let mine = b"my own film".to_vec();
    let clip = content("selftest.mkv", "1.0.0").len();
    // One signed manifest is enough for our own files; without any everything stays.
    for (broken, left) in [(0, 3), (1, 4), (2, 11)] {
        let d = TestDir::new("addon-foreign-one");
        sim::copy_tree(&start, &d);
        let folder = generation(&d, &a);
        std::fs::write(folder.join("selftest.mkv"), mine.repeat(200)[..clip].to_vec()).unwrap();
        std::fs::write(folder.join("holiday.mkv"), &mine).unwrap();
        std::fs::write(addons(&d).join("notes.txt"), &mine).unwrap();
        let outside = d.join("outside");
        std::fs::write(&outside, "outside").unwrap();
        std::fs::remove_file(folder.join("SOURCE.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, folder.join("SOURCE.txt")).unwrap();
        if broken > 0 {
            damage(&folder.join(MANIFEST_FILE));
        }
        if broken > 1 {
            damage(&addons(&d).join(format!("channel/{short}.manifest")));
        }
        let before = files(&addons(&d));
        let removed = here(&d).remove().unwrap();
        let after = files(&addons(&d));
        assert!(after.iter().filter(|(f, _)| !f.starts_with("state-")).all(|(f, bytes)| before.get(f) == Some(bytes)), "{broken}");
        let engine = folder.join("pocketmedia.so");
        assert_eq!(engine.exists(), broken == 2, "{broken}");
        assert!(folder.join("selftest.mkv").exists() && folder.join("holiday.mkv").exists() && folder.join("SOURCE.txt").is_symlink(), "{broken}");
        assert_eq!(std::fs::read(&outside).unwrap(), b"outside");
        assert!(removed.left > left, "{broken}: {removed:?}, {:?}", after.keys());
        // It is said again when it is removed again, and none of it is in the way of a new installation.
        assert_eq!(here(&d).remove().unwrap(), removed, "{broken}");
        assert_eq!(try_install(&d, &a).unwrap(), Installed::New, "{broken}");
        assert_eq!(runs(&d), Some(a.sha256.clone()), "{broken}");
    }
}

/// An older list is ours under any name. What lies under the name it should have is somebody else's then, and stays.
#[test]
fn only_the_files_an_old_list_was_read_from_are_deleted() {
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    let old = super::super::channel::stem(&a.list.list);
    for foreign in [&["json", "sig"][..], &["json"], &["sig"], &[]] {
        let d = TestDir::new("addon-renamed-list");
        install(&d, &a);
        let at = |name: &str, end: &str| addons(&d).join(format!("channel/{name}.{end}"));
        for end in ["json", "sig"] {
            std::fs::rename(at(&old, end), at("copy", end)).unwrap();
        }
        for end in foreign {
            std::fs::write(at(&old, end), format!("my own {end}")).unwrap();
        }
        install(&d, &b);
        confirm(&d);
        here(&d).tidy().unwrap();
        let theirs = || for end in ["json", "sig"] {
            let there = std::fs::read(at(&old, end)).ok();
            assert_eq!(there, foreign.contains(&end).then(|| format!("my own {end}").into_bytes()), "{foreign:?}");
        };
        theirs();
        assert!(!at("copy", "json").exists() && !at("copy", "sig").exists(), "{foreign:?}: the pair that was read goes");
        assert_eq!(runs(&d), Some(b.sha256.clone()));

        // The list that counts stays under any name, and only it isn't counted.
        let new = super::super::channel::stem(&b.list.list);
        for end in ["json", "sig"] {
            std::fs::rename(at(&new, end), at("newest", end)).unwrap();
        }
        std::fs::write(at(&new, "json"), "mine too").unwrap();
        assert_eq!(here(&d).remove().unwrap().left, foreign.len() + 1, "{foreign:?}");
        theirs();
        assert_eq!(std::fs::read(at(&new, "json")).unwrap(), b"mine too");
        assert!(at("newest", "json").exists() && at("newest", "sig").exists());
    }
}

/// What a stopped unpacking leaves is told from somebody's file by its bytes alone.
#[test]
fn an_unfinished_file_goes_only_if_the_package_begins_with_it() {
    let a = offer("1.0.0", 7);
    let start = TestDir::new("addon-part");
    // The program stops while the clip is being written.
    let gone = Cell::new(false);
    sim::insert(&start, |c| c.rule = Some(Box::new(move |op, name| {
        gone.set(gone.get() || op == Op::SyncFile && name.starts_with("selftest.mkv."));
        gone.get().then_some(Fault::Errno(libc::ENODEV))
    })));
    let stopped = try_install_and_leave(&start, &a);
    sim::eject();
    let part = std::fs::read_dir(&stopped).unwrap().flatten().map(|e| e.path()).find(|p| p.to_str().unwrap().ends_with(".part")).expect("a fragment");
    let token = part.file_name().unwrap().to_str().unwrap().split('.').nth(2).unwrap().to_string();
    let untouched = stopped.join(format!("SOURCE.txt.{token}.part"));
    let clip = content("selftest.mkv", "1.0.0");
    for (what, bytes, stays) in [
        ("ours, half", clip[..100].to_vec(), false),
        ("ours, whole", clip.clone(), false),
        ("one byte differs", { let mut b = clip[..100].to_vec(); b[99] ^= 1; b }, true),
        ("somebody's, as long", vec![7; clip.len()], true),
        ("somebody's, shorter", vec![7; 5], true),
        ("longer than the file", [&clip[..], b"x"].concat(), true),
    ] {
        for package in [true, false] {
            let d = TestDir::new("addon-part-one");
            sim::copy_tree(&start, &d);
            let at = |p: &Path| d.join(p.strip_prefix(&*start).unwrap());
            std::fs::write(at(&part), &bytes).unwrap();
            std::fs::write(at(&untouched), &content("SOURCE.txt", "1.0.0")[..50]).unwrap();
            if !package {
                std::fs::remove_dir_all(addons(&d).join("dl")).unwrap();
            }
            let left = here(&d).tidy().unwrap();
            let kept = std::fs::read(at(&part)).ok();
            assert_eq!(kept, (stays || !package).then(|| bytes.clone()), "{what}, package {package}");
            assert_eq!(at(&untouched).exists(), !package, "{what}: the one beside it");
            assert_eq!(left, if !package { 2 } else { usize::from(stays) }, "{what}, package {package}");
            install(&d, &a);
            assert_eq!(runs(&d), Some(a.sha256.clone()));
            assert_eq!(std::fs::read(at(&part)).ok(), kept, "{what}: nobody touches it again");
        }
    }
}

/// Installs until the rule of the inserted card stops it, and gives back the folder it was unpacking into.
fn try_install_and_leave(data: &Path, offer: &Offer) -> PathBuf {
    assert!(try_install(data, offer).is_err());
    let name = state(data).staging.or_else(|| state(data).removing.into_iter().next()).expect("the pointer knows the folder");
    addons(data).join(name)
}

#[test]
fn a_foreign_download_stays() {
    let d = TestDir::new("addon-dl");
    let a = offer("1.0.0", 7);
    install(&d, &a);
    let package = &a.list.list.packages[0];
    let dl = addons(&d).join("dl");
    // Ours: the whole package, and the beginning of another try.
    let place = TestDir::new("addon-dl-place");
    std::fs::write(place.join(package.file_name()), &a.package).unwrap();
    std::fs::create_dir_all(&dl).unwrap();
    drop(copy_from_card(package, &[place.to_path_buf()], &dl, &AtomicBool::new(false), &|_| {}).unwrap());
    let whole = std::fs::read(dl.join(format!("{}.part", package.sha256))).unwrap();
    std::fs::write(dl.join(format!("{}.1.part", package.sha256)), &whole[..Part::HEADER as usize + 77]).unwrap();
    // Under our names and with our header, but not our bytes; and only a piece of the header.
    let mut swapped = whole.clone();
    swapped[Part::HEADER as usize..].fill(9);
    std::fs::write(dl.join(format!("{}.2.part", package.sha256)), &swapped).unwrap();
    std::fs::write(dl.join(format!("{}.3.part", package.sha256)), &whole[..20]).unwrap();
    assert_eq!(here(&d).remove().unwrap().left, 2);
    let left = files(&dl);
    assert_eq!(left.len(), 2);
    assert_eq!(left[&format!("{}.2.part", package.sha256)], swapped);
}

/// As a power cut in the rename can leave it on FAT: the folder stands under both names.
#[test]
fn one_folder_under_two_names_is_left_alone() {
    let start = TestDir::new("addon-twin");
    let (a, b) = (offer("1.0.0", 7), offer("1.0.1", 8));
    install(&start, &a);
    confirm(&start);
    let twin = addons(&start).join(".new-0123456789abcdef0123456789abcdef");
    let other = TestDir::new("addon-twin-b");
    install(&other, &b);
    sim::copy_tree(&generation(&other, &b), &twin);
    sim::copy_tree(&generation(&other, &b), &generation(&start, &b));
    let addons_ = Addons::open_with(&start, &key()).unwrap().unwrap();
    let lock = addons_.lock().unwrap();
    // Named in the pointer first, as the installer does.
    let mut pointer = addons_.change_only(&lock).unwrap();
    pointer.write(|s| s.staging = Some(twin.file_name().unwrap().to_str().unwrap().into())).unwrap();
    drop(pointer);
    drop(lock);

    let before = (files(&twin), files(&generation(&start, &b)));
    for _ in 0..2 {
        assert!(matches!(try_install(&start, &b), Err(Fail::Trouble(Trouble::CheckCard))));
        assert!(matches!(here(&start).tidy(), Err(Fail::Trouble(Trouble::CheckCard))));
        assert_eq!(runs(&start), Some(a.sha256.clone()));
    }
    let removed = here(&start).remove().unwrap();
    assert!(removed.check_card);
    assert_eq!(runs(&start), None);
    assert!(!generation(&start, &a).exists());
    assert_eq!((files(&twin), files(&generation(&start, &b))), before);
    // Still so the next time, until one of them is gone.
    assert!(matches!(try_install(&start, &b), Err(Fail::Trouble(Trouble::CheckCard))));
    std::fs::remove_dir_all(&twin).unwrap();
    install(&start, &b);
    assert_eq!(runs(&start), Some(b.sha256));
}

#[test]
fn a_lost_pointer_starts_nothing_until_the_player_repairs_it() {
    let start = TestDir::new("addon-lost");
    let a = offer("1.0.0", 7);
    install(&start, &a);
    let b = offer_with("1.0.1", 8, &[a.sha256.clone()], |_| {});
    install(&start, &b);
    let places = ["state-a.json", "state-b.json"];
    let lose: [&dyn Fn(&Path); 3] = [
        &|at| places.iter().for_each(|p| damage(&at.join(p))),
        &|at| places.iter().for_each(|p| std::fs::write(at.join(p), vec![0; 16 << 10]).unwrap()),
        &|at| places.iter().for_each(|p| std::fs::remove_file(at.join(p)).unwrap()),
    ];
    for (at, lose) in lose.iter().enumerate() {
        let d = TestDir::new("addon-lost-one");
        sim::copy_tree(&start, &d);
        lose(&addons(&d));
        assert!(matches!(here(&d).start(), Err(Fail::Trouble(Trouble::Repair))), "{at}");
        let before = files(&addons(&d));
        assert!(matches!(try_install(&d, &b), Err(Fail::Trouble(Trouble::Repair))), "{at}");
        assert!(matches!(here(&d).tidy(), Err(Fail::Trouble(Trouble::Repair))), "{at}");
        assert_eq!(files(&addons(&d)).get("channel"), before.get("channel"));
        assert!(is_whole(&d, &b), "{at}");
        let forgets = offer("1.0.2", 9);
        assert!(matches!(install_as(&here(&d), &forgets, true), Err(Fail::Refused(Refusal::ForgetsBlocked))), "{at}: a repair unblocks nothing");
        assert_eq!(install_as(&here(&d), &b, true).unwrap(), Installed::New, "{at}");
        assert_eq!(runs(&d), Some(b.sha256.clone()), "{at}");
    }
    // One place is enough.
    damage(&addons(&start).join(places[0]));
    assert_eq!(runs(&start), Some(b.sha256));
}

/// With no room for a third version the one on trial goes first, and the good one is active until the new one is there.
#[test]
fn a_correction_fits_even_when_three_versions_do_not() {
    let d = TestDir::new("addon-room");
    let (a, b, c) = (offer("1.0.0", 7), offer("1.0.1", 8), offer("1.0.2", 9));
    install(&d, &a);
    let tight = |card: &DirFd, _: u64| {
        let versions = card.open_subdir(OsStr::new(POCKET_MEDIA)).unwrap().read_all_entries().unwrap().len();
        (versions < 2).then(some_room)
    };
    let mut full = here(&d);
    full.room = |_, _| None;
    match install_as(&full, &b, false) {
        Err(Fail::NoSpace { need, free: Some(_) }) => assert!(need > crate::web::files::RESERVE + b.package.len() as u64),
        other => panic!("{other:?}"),
    }
    assert_eq!(runs(&d), Some(a.sha256.clone()));
    confirm(&d);
    install(&d, &b);
    // It stays where that wouldn't help: with far too little room, with room that can't be told, or with a broken good one.
    let kept = generation(&d, &a).join("pocketmedia.so");
    let engine = std::fs::read(&kept).unwrap();
    for (free, broken) in [(Some(1000), false), (None, false), (Some(u64::MAX), true)] {
        if broken {
            damage(&kept);
        }
        full.free = match free { Some(1000) => |_| Some(1000), None => |_| None, _ => |_| Some(u64::MAX) };
        let result = install_as(&full, &c, false);
        assert!(matches!(result, Err(Fail::NoSpace { free: f, .. }) if f == free), "{free:?}: {result:?}");
        assert_eq!(runs(&d), Some(b.sha256.clone()), "{free:?}");
        assert!(is_whole(&d, &b), "{free:?}");
    }
    std::fs::write(&kept, engine).unwrap();
    let mut here = here(&d);
    here.room = tight;
    assert_eq!(install_as(&here, &c, false).unwrap(), Installed::New);
    assert!(is_whole(&d, &a) && !generation(&d, &b).exists() && is_whole(&d, &c));
    assert_eq!((state(&d).active, state(&d).good), (Some(c.sha256), Some(a.sha256)));
}

#[test]
fn only_one_writer_at_a_time_and_a_stop_is_heard() {
    let d = TestDir::new("addon-busy");
    let a = offer("1.0.0", 7);
    install(&d, &a);
    let addons_ = Addons::open_with(&d, &key()).unwrap().unwrap();
    let lock = addons_.lock().unwrap();
    assert!(matches!(try_install(&d, &offer("1.0.1", 8)), Err(Fail::Trouble(Trouble::Busy))));
    assert!(matches!(here(&d).remove(), Err(NotRemoved::Nothing(Trouble::Busy))));
    assert_eq!(runs(&d), Some(a.sha256.clone()), "starting needs no lock");
    drop(lock);
    let b = offer("1.0.1", 8);
    let place = TestDir::new("addon-busy-place");
    std::fs::write(place.join(b.list.list.packages[0].file_name()), &b.package).unwrap();
    let stop = AtomicBool::new(false);
    let result = here(&d).install(&b.list, false, &mut |p, folder| {
        let file = copy_from_card(p, &[place.to_path_buf()], folder, &stop, &|_| {});
        stop.store(true, Ordering::Relaxed);
        file
    }, &stop);
    assert!(matches!(result, Err(Fail::Stopped)));
    assert_eq!(runs(&d), Some(a.sha256));
    assert!(files(&addons(&d)).keys().all(|f| !f.contains(".new-")));
}

/// A power-off waits only for the short steps, not while a package is unpacked or its clip plays.
#[test]
fn unpacking_does_not_hold_up_a_power_off() {
    let d = TestDir::new("addon-guard");
    let mut here = here(&d);
    here.play = Box::new(|_| Ok(()));
    sim::insert(&d, |c| c.rule = Some(Box::new(|op, name| {
        // Other tests may change something at the same time, so only what this one must count is asked.
        if op == Op::Name && name.starts_with("1.0.0-") {
            assert!(crate::store::changing(), "the move to the final name");
        }
        None
    })));
    let result = install_as(&here, &offer("1.0.0", 7), false);
    sim::eject();
    assert_eq!(result.unwrap(), Installed::New);
}

/// The largest state there can be fits a place twice.
#[test]
fn the_fullest_pointer_stays_under_eight_kilobytes() {
    let hash = |n: usize| sha256_hex(format!("{n}").as_bytes());
    let state = State {
        active: Some(hash(0)),
        good: Some(hash(1)),
        bad: (2..6).map(hash).collect(),
        staging: Some(state::new_staging().unwrap()),
        removing: (6..14).map(hash).collect(),
        channel: super::super::channel::ChannelState {
            serial: super::super::catalog::MAX_SERIAL,
            list_sha256: hash(20),
            revoked: (100..164).map(hash).collect(),
        },
    };
    let size = serde_json::to_vec(&state).unwrap().len();
    assert!(size < 8 << 10, "{size}");
}
