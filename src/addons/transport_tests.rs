use super::super::catalog::list_url_for;
use super::super::testkit::{hash, key, list_of, LIST, LIST_SIG};
use super::*;
use crate::testutil::TestDir;
use std::cell::RefCell;

/// A server's answers, and what it was asked: address and first byte.
#[derive(Default)]
struct Server {
    answers: RefCell<Vec<(Head, Vec<u8>, Option<Failure>)>>,
    asked: RefCell<Vec<(String, u64)>>,
}

struct Sent(io::Cursor<Vec<u8>>, Option<Failure>);

impl Body for Sent {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failure> {
        match self.0.read(buf).unwrap() {
            0 => self.1.take().map_or(Ok(0), Err),
            n => Ok(n),
        }
    }
}

impl Wire for Server {
    fn ask<'a>(&'a self, address: &Address, from: u64, _: &'a AtomicBool) -> Result<(Head, Box<dyn Body + 'a>), Failure> {
        self.asked.borrow_mut().push((address.as_str().to_string(), from));
        let mut answers = self.answers.borrow_mut();
        assert!(!answers.is_empty(), "one request too many: {address:?} from {from}");
        let (head, body, end) = answers.remove(0);
        Ok((head, Box::new(Sent(io::Cursor::new(body), end))))
    }
}

impl Server {
    fn then(self, status: u16, body: &[u8]) -> Server {
        self.with(Head { status, length: Some(body.len() as u64), ..Head::default() }, body, None)
    }
    fn part(self, range: &str, body: &[u8]) -> Server {
        self.with(Head { status: 206, range: Some(range.into()), ..Head::default() }, body, None)
    }
    fn to(self, location: &str) -> Server {
        self.with(Head { status: 302, location: Some(location.into()), ..Head::default() }, b"moved", None)
    }
    fn with(self, head: Head, body: &[u8], end: Option<Failure>) -> Server {
        self.answers.borrow_mut().push((head, body.to_vec(), end));
        self
    }
    fn hosts(&self) -> Vec<String> {
        self.asked.borrow().iter().map(|(a, _)| a.split('/').nth(2).unwrap().to_string()).collect()
    }
    fn starts(&self) -> Vec<u64> {
        self.asked.borrow().iter().map(|(_, from)| *from).collect()
    }
}

const FILE: &[u8] = b"0123456789abcdefghij";
const GO: AtomicBool = AtomicBool::new(false);

fn package() -> Package {
    let mut p = list_of(7, &[], "").list.packages.remove(0);
    (p.size, p.sha256) = (FILE.len() as u64, crate::signed_data::sha256_hex(FILE));
    p
}

fn get(server: &Server, dir: &Path) -> Result<Vec<u8>, Failure> {
    download(server, &package(), dir, &GO, &|_| {}).map(rest_of)
}

fn rest_of(mut file: File) -> Vec<u8> {
    let mut out = Vec::new();
    file.read_to_end(&mut out).unwrap();
    out
}

/// A handheld without a network.
struct Offline;

impl Wire for Offline {
    fn ask<'a>(&'a self, _: &Address, _: u64, _: &'a AtomicBool) -> Result<(Head, Box<dyn Body + 'a>), Failure> {
        Err(Failure::Unreachable)
    }
}

/// A download that stopped after `have`.
fn stopped_after(dir: &Path, have: &[u8]) {
    let mut bytes = Want::of(&package()).header();
    bytes.extend(have);
    std::fs::write(part_file(dir), bytes).unwrap();
}

fn part_file(dir: &Path) -> PathBuf {
    dir.join(format!("{}.part", package().sha256))
}

/// Every file in `dir` by its name, with all its bytes.
fn files(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let read = |e: std::fs::DirEntry| (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap());
    std::fs::read_dir(dir).unwrap().map(|e| read(e.unwrap())).collect()
}

fn arrived(dir: &Path) -> Vec<u8> {
    std::fs::read(part_file(dir)).unwrap()[Part::HEADER as usize..].to_vec()
}

#[test]
fn a_download_follows_github_to_its_files() {
    let dir = TestDir::new("addon-get");
    let server = Server::default().to("https://release-assets.githubusercontent.com/x?sig=secret").then(200, FILE);
    assert_eq!(get(&server, &dir).unwrap(), FILE);
    assert_eq!(server.hosts(), ["github.com", "release-assets.githubusercontent.com"]);
}

#[test]
fn nothing_is_sent_to_an_address_that_is_not_allowed() {
    for bad in [
        "http://github.com/x",
        "https://example.com/x",
        "https://github.com.example.com/x",
        concat!("https://github.com", "@", "example.com/x"),
        concat!("https://user", "@", "github.com/x"),
        "https://github.com:8443/x",
        concat!("https://github.com\\", "@", "example.com/x"),
        "https://GitHub.com/x",
        "https://github.com/x y",
        "https://github.com/x\"\noutput = \"/etc/passwd",
        "//example.com/x",
        "file:///etc/passwd",
        "x",
        "",
    ] {
        let dir = TestDir::new("addon-redirect");
        // The bad address is in the middle: a check of the last one alone would miss it.
        let server = Server::default().to(bad).to("https://github.com/fine").then(200, FILE);
        assert_eq!(get(&server, &dir), Err(Failure::NotAllowed), "{bad:?}");
        assert_eq!(server.hosts(), ["github.com"], "{bad:?} was asked");
    }
}

#[test]
fn four_redirects_are_followed_and_the_fifth_is_not() {
    let chain = |n: usize| (0..n).fold(Server::default(), |s, i| s.to(&format!("/hop{i}")));
    let dir = TestDir::new("addon-hops");
    let server = chain(5).then(200, FILE);
    assert_eq!(get(&server, &dir), Err(Failure::TooManyRedirects));
    assert_eq!(server.asked.borrow().len(), 5, "the first address and four more");
    assert_eq!(get(&chain(4).then(200, FILE), &dir).unwrap(), FILE);
}

#[test]
fn an_address_is_shown_without_its_signature() {
    let address = Address::check("https://github.com/a/b?token=secret").unwrap();
    assert_eq!(format!("{address:?}"), "https://github.com/a/b");
}

#[test]
fn a_stopped_download_goes_on_where_it_was() {
    let dir = TestDir::new("addon-resume");
    let broken = Server::default().with(Head { status: 200, ..Head::default() }, &FILE[..8], Some(Failure::Broke));
    assert_eq!(get(&broken, &dir), Err(Failure::Broke));
    assert_eq!(arrived(&dir), &FILE[..8]);
    let server = Server::default().part("bytes 8-19/20", &FILE[8..]);
    assert_eq!(get(&server, &dir).unwrap(), FILE);
    assert_eq!(server.starts(), [8]);
    assert_eq!(arrived(&dir), &FILE[..8], "the earlier file isn't written to");
    // Complete already: nothing is asked.
    assert_eq!(get(&Server::default(), &dir).unwrap(), FILE);
}

#[test]
fn a_server_that_sends_everything_again_starts_the_file_over() {
    let dir = TestDir::new("addon-200");
    stopped_after(&dir, b"XXXXX");
    assert_eq!(get(&Server::default().then(200, FILE), &dir).unwrap(), FILE);
}

#[test]
fn another_part_than_the_one_asked_for_is_refused() {
    for range in ["bytes 7-19/20", "bytes 9-19/20", "bytes 8-19/21", "bytes 8-18/20", "bytes 8-19/*", "bytes */20", "8-19/20", ""] {
        let dir = TestDir::new("addon-206");
        stopped_after(&dir, &FILE[..8]);
        assert_eq!(get(&Server::default().part(range, &FILE[8..]), &dir), Err(Failure::Answer), "{range:?}");
        assert_eq!(arrived(&dir), &FILE[..8], "{range:?}: what was there stays");
    }
    let dir = TestDir::new("addon-206-first");
    assert_eq!(get(&Server::default().part("bytes 0-19/20", FILE), &dir), Err(Failure::Answer), "a part nobody asked for");
}

#[test]
fn a_part_the_server_does_not_know_is_started_over_once() {
    let dir = TestDir::new("addon-416");
    stopped_after(&dir, &FILE[..8]);
    let server = Server::default().then(416, b"").then(200, FILE);
    assert_eq!(get(&server, &dir).unwrap(), FILE);
    assert_eq!(server.starts(), [8, 0]);
    let dir = TestDir::new("addon-416-twice");
    stopped_after(&dir, &FILE[..8]);
    assert_eq!(get(&Server::default().then(416, b"").then(416, b""), &dir), Err(Failure::Answer));
}

#[test]
fn a_damaged_beginning_costs_one_new_try() {
    let dir = TestDir::new("addon-damaged");
    stopped_after(&dir, b"XXXXXXXX");
    let server = Server::default().part("bytes 8-19/20", &FILE[8..]).then(200, FILE);
    assert_eq!(get(&server, &dir).unwrap(), FILE);
    assert_eq!(server.starts(), [8, 0]);
    // A whole file that is another one isn't asked for again.
    let dir = TestDir::new("addon-other");
    assert_eq!(get(&Server::default().then(200, &[b'X'; 20]), &dir), Err(Failure::Damaged));
}

/// No size in the answer: the bytes are counted as they come.
#[test]
fn the_first_byte_too_many_ends_it() {
    let dir = TestDir::new("addon-big");
    let long = [FILE, b"!"].concat();
    let server = Server::default().with(Head { status: 200, ..Head::default() }, &long, None);
    assert_eq!(get(&server, &dir), Err(Failure::TooBig));
    assert_eq!(arrived(&dir), b"");
    assert_eq!(get(&Server::default().then(200, &long), &dir), Err(Failure::Answer), "announced with another size");
    let short = Server::default().with(Head { status: 200, ..Head::default() }, &FILE[..19], None);
    assert_eq!(get(&short, &dir), Err(Failure::Broke), "one byte too few");
}

#[test]
fn a_file_that_is_not_our_download_is_left_alone() {
    // The last one is ours: the power went while its header was written.
    for other in [&b"somebody's notes"[..], &[b'x'; 300], b"", &Want::of(&package()).header()[..100]] {
        let dir = TestDir::new("addon-foreign");
        std::fs::write(part_file(&dir), other).unwrap();
        assert_eq!(get(&Server::default().then(200, FILE), &dir).unwrap(), FILE);
        assert_eq!(std::fs::read(part_file(&dir)).unwrap(), other);
    }
    // A link would lead the download into another file.
    let dir = TestDir::new("addon-link");
    let other = dir.join("other");
    std::fs::write(&other, b"").unwrap();
    std::os::unix::fs::symlink(&other, part_file(&dir)).unwrap();
    assert_eq!(get(&Server::default().then(200, FILE), &dir).unwrap(), FILE);
    assert_eq!(std::fs::read(&other).unwrap(), b"");
    assert!(part_file(&dir).is_symlink());
}

/// What may stand behind a header of ours: as many bytes as the package has, more of them, and a beginning.
const EXCHANGED: [&[u8]; 4] = [&[b'X'; 20], &[b'X'; 21], b"0123456789abcdefghij and more", b"XXXXXXXX"];

#[test]
fn with_no_package_to_be_had_the_folder_stays_as_it_is() {
    for bytes in EXCHANGED {
        let (dir, card) = (TestDir::new("addon-kept"), TestDir::new("addon-kept-card"));
        stopped_after(&dir, bytes);
        let before = files(&dir);
        let shown = String::from_utf8_lossy(bytes);
        let got = download(&Offline, &package(), &dir, &GO, &|_| {});
        assert_eq!(got.unwrap_err(), Failure::Unreachable, "{shown}");
        assert_eq!(files(&dir), before, "{shown}: download");
        let got = copy_from_card(&package(), &[card.to_path_buf()], &dir, &GO, &|_| {});
        assert_eq!(got.unwrap_err(), Failure::Missing, "{shown}");
        assert_eq!(files(&dir), before, "{shown}: copy");
    }
}

#[test]
fn a_new_beginning_leaves_the_exchanged_file_as_it_is() {
    let kept = |bytes: &[u8], how: &str, get: &dyn Fn(&Path) -> Result<Vec<u8>, Failure>| {
        let dir = TestDir::new("addon-beside");
        stopped_after(&dir, bytes);
        assert_eq!(get(&dir).unwrap(), FILE, "{how}");
        assert_eq!(arrived(&dir), bytes, "{how}");
        assert_eq!(files(&dir).len(), 2, "{how}: one file beside it");
    };
    let card = TestDir::new("addon-beside-card");
    std::fs::write(card.join(package().file_name()), FILE).unwrap();
    for bytes in EXCHANGED {
        kept(bytes, "200", &|dir| get(&Server::default().then(200, FILE), dir));
        kept(bytes, "card", &|dir| copy_from_card(&package(), &[card.to_path_buf()], dir, &GO, &|_| {}).map(rest_of));
    }
    kept(b"XXXXXXXX", "416", &|dir| get(&Server::default().then(416, b"").then(200, FILE), dir));
    let rest = || Server::default().part("bytes 8-19/20", &FILE[8..]);
    kept(b"XXXXXXXX", "206 and the wrong hash", &|dir| get(&rest().then(200, FILE), dir));
    // Also when the new beginning comes to nothing.
    let dir = TestDir::new("addon-beside-broken");
    stopped_after(&dir, b"XXXXXXXX");
    assert_eq!(get(&Server::default().part("bytes 8-19/20", &[&FILE[8..], b"!"].concat()), &dir), Err(Failure::TooBig));
    assert_eq!(arrived(&dir), b"XXXXXXXX");
}

#[test]
fn a_damaged_beginning_is_not_tried_again() {
    let dir = TestDir::new("addon-newest");
    stopped_after(&dir, b"XXXXXXXXXXXX");
    let broken = Server::default().then(416, b"").with(Head { status: 200, ..Head::default() }, &FILE[..5], Some(Failure::Broke));
    assert_eq!(get(&broken, &dir), Err(Failure::Broke));
    let server = Server::default().part("bytes 5-19/20", &FILE[5..]);
    assert_eq!(get(&server, &dir).unwrap(), FILE);
    assert_eq!(server.starts(), [5], "the newer file is the one to go on with");
    assert_eq!(arrived(&dir), b"XXXXXXXXXXXX");
}

#[test]
fn a_stop_keeps_what_has_arrived() {
    let dir = TestDir::new("addon-stop");
    let stop = AtomicBool::new(false);
    let server = Server::default().with(Head { status: 200, ..Head::default() }, &FILE[..8], Some(Failure::Broke));
    let got = download(&server, &package(), &dir, &stop, &|have| if have > 0 { stop.store(true, Ordering::Relaxed) });
    assert_eq!(got.unwrap_err(), Failure::Stopped);
    assert_eq!(arrived(&dir), &FILE[..8]);
}

#[test]
fn list_and_signature_of_two_releases_are_fetched_once_more() {
    let kept = list_of(6, &[], "");
    let half = || Server::default().then(200, LIST).then(200, &kept.sig);
    // The second try gets a whole pair.
    let server = half().then(200, LIST).then(200, LIST_SIG);
    assert!(matches!(fetch_list(&server, &key(), None, &GO), Ok(Fetched::New(l)) if l.list.raw == LIST));
    // Still half a pair: the last checked list, or a plain "not ready".
    let twice = || half().then(200, LIST).then(404, b"");
    let kept = Listed { from: list_url(), list: kept.clone() };
    assert_eq!(fetch_list(&twice(), &key(), Some(&kept), &GO), Ok(Fetched::Kept(kept.clone())));
    assert_eq!(fetch_list(&twice(), &key(), None, &GO), Err(Failure::NotReady));
}

/// What is really asked for, address by address: nothing goes to the other channel, not even when this one has no list.
#[test]
fn a_test_build_and_a_release_each_keep_to_their_own_channel() {
    let kept_of = |app: &str| Listed { from: list_url_for(app), list: list_of(6, &[], "") };
    for (app, other, channel) in [("1.1.0-beta.1", "1.1.0", "addons-channel-beta"), ("1.1.0", "1.1.0-beta.1", "addons-channel")] {
        let url = format!("https://github.com/robbyczgw-cla/pocket-ui/releases/download/{channel}/addons.json");
        let fetch = |server: &Server, kept: &Listed| fetch_from(list_url_for(app), server, &key(), Some(kept), &GO);
        let asked = |server: &Server| server.asked.borrow().iter().map(|(a, _)| a.clone()).collect::<Vec<_>>();

        let there = Server::default().then(200, LIST).then(200, LIST_SIG);
        assert!(matches!(fetch(&there, &kept_of(other)), Ok(Fetched::New(l)) if l.list.raw == LIST && l.from == url), "{app}");
        assert_eq!(asked(&there), [url.clone(), format!("{url}.sig")], "{app}");

        let gone = || Server::default().then(404, b"").then(404, b"");
        let server = gone();
        assert_eq!(fetch(&server, &kept_of(other)), Err(Failure::NotReady), "{app}: the other channel's list is no stand-in");
        assert_eq!(asked(&server), [url.clone(), url], "{app}");
        assert_eq!(fetch(&gone(), &kept_of(app)), Ok(Fetched::Kept(kept_of(app))), "{app}");
    }
}

#[test]
fn a_list_stops_at_64_kib_whatever_the_server_announces() {
    let long = vec![b' '; MAX_LIST as usize + 1];
    for length in [None, Some(10), Some(long.len() as u64)] {
        let server = Server::default().with(Head { status: 200, length, ..Head::default() }, &long, None);
        assert_eq!(fetch_list(&server, &key(), None, &GO), Err(Failure::TooBig));
    }
}

#[test]
fn files_the_player_put_on_the_card_are_read_and_stay() {
    let (dir, empty, card) = (TestDir::new("addon-dl"), TestDir::new("addon-card-1"), TestDir::new("addon-card-2"));
    let places = [empty.to_path_buf(), card.to_path_buf()];
    let name = package().file_name();
    let copy = || copy_from_card(&package(), &places, &dir, &GO, &|_| {}).map(rest_of);
    assert_eq!(list_on_card(&places, &key()), None);
    assert_eq!(copy(), Err(Failure::Missing));

    std::fs::write(card.join("addons.json"), LIST).unwrap();
    std::fs::write(card.join("addons.json.sig"), LIST_SIG).unwrap();
    assert_eq!(list_on_card(&places, &key()).unwrap().raw, LIST);
    std::fs::write(card.join("addons.json.sig"), hash("no signature")).unwrap();
    assert_eq!(list_on_card(&places, &key()), None);

    // A broken copy in the first place doesn't hide the good one in the second.
    std::fs::write(empty.join(&name), &FILE[..19]).unwrap();
    assert_eq!(copy(), Err(Failure::Damaged));
    std::fs::write(card.join(&name), FILE).unwrap();
    assert_eq!(copy().unwrap(), FILE);
    assert_eq!(std::fs::read(card.join(&name)).unwrap(), FILE);
    assert_eq!(std::fs::read(empty.join(&name)).unwrap(), &FILE[..19]);
}
