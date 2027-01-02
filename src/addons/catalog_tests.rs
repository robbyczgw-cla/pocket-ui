use super::super::testkit::{changed, hash, key, sign, LIST, LIST_SIG};
use super::*;
use serde_json::{json, Value};

fn read(raw: &[u8]) -> Result<List, Invalid> {
    SignedList::read(raw, &sign(raw), &key()).map(|l| l.list)
}

fn with(change: impl FnOnce(&mut Value)) -> Result<List, Invalid> {
    read(&changed(LIST, change))
}

#[test]
fn a_signed_list_names_its_package_and_where_it_is() {
    let list = SignedList::read(LIST, LIST_SIG, &key()).unwrap().list;
    assert_eq!((list.serial, list.packages.len()), (7, 1));
    assert_eq!(list.revoked, [hash("a blocked version")].into());
    let p = &list.packages[0];
    assert_eq!(p.version, Version(1, 0, 0));
    assert_eq!(p.url(), "https://github.com/robbyczgw-cla/pocket-ui/releases/download/addon-pocket-media-1.0.0/pocket-media-1.0.0-linux-aarch64-glibc2.17.tar.gz");
}

#[test]
fn the_version_the_app_was_built_as_chooses_the_channel() {
    let of = |channel: &str| format!("https://github.com/robbyczgw-cla/pocket-ui/releases/download/{channel}/addons.json");
    for app in ["1.1.0-beta.1", "1.1.0-rc.1", "1.1.0-rc.1+build-2", "1.2.0-beta.3+7"] {
        assert_eq!(list_url_for(app), of("addons-channel-beta"), "{app}");
    }
    for app in ["1.1.0", "1.1.0+build-2", "1.1.0+a-b.c-d", "2.0.0"] {
        assert_eq!(list_url_for(app), of("addons-channel"), "{app}");
    }
    assert_eq!(list_url(), list_url_for(crate::update::app_version()));
}

#[test]
fn only_our_signature_over_these_very_bytes_counts() {
    assert_eq!(SignedList::read(LIST, LIST_SIG, &crate::signed_data::PUBLIC_KEY), Err(Invalid::Signature), "the test key is not the app's");
    let mut other = LIST.to_vec();
    other.push(b'\n');
    assert_eq!(SignedList::read(&other, LIST_SIG, &key()), Err(Invalid::Signature));
}

/// Everything we publish is signed with one key, so another catalogue's signature is a good one.
#[test]
fn a_signed_document_of_another_kind_is_never_a_list() {
    for schema in ["pocket-ui-addon-runtime/1", "pocket-ui-addons/2", ""] {
        assert_eq!(with(|d| d["schema"] = json!(schema)), Err(Invalid::Schema), "{schema:?}");
    }
    assert_eq!(with(|d| { d.as_object_mut().unwrap().remove("schema"); }), Err(Invalid::Schema));
}

#[test]
fn sizes_are_checked_before_the_signature() {
    let mut long = LIST.to_vec();
    long.resize(MAX_LIST as usize, b' ');
    assert!(read(&long).is_ok(), "64 KiB is allowed");
    long.push(b' ');
    assert_eq!(read(&long), Err(Invalid::Size));
    assert_eq!(read(b""), Err(Invalid::Size));
    let mut sig = LIST_SIG.to_vec();
    sig.resize(MAX_SIG as usize + 1, b'\n');
    assert_eq!(SignedList::read(LIST, &sig, &key()), Err(Invalid::Size));
}

#[test]
fn a_document_that_can_be_read_in_two_ways_is_refused() {
    let text = std::str::from_utf8(LIST).unwrap();
    for (from, to) in [
        ("\"serial\": 7", "\"serial\": 7, \"serial\": 8"),
        ("\"serial\": 7", "\"serial\": 7.0"),
        ("\"serial\": 7", "\"serial\": -7"),
        ("\"serial\": 7", "\"serial\": \"7\""),
        ("\"serial\": 7", "\"serial\": 0"),
        ("\"serial\": 7", "\"serial\": 9007199254740992"),
        ("\"serial\": 7,", ""),
        ("\"serial\": 7", "\"serial\": 7, \"note\": 1"),
        ("\"version\": \"1.0.0\"", "\"version\": \"1.0.0\", \"version\": \"1.0.1\""),
    ] {
        assert!(text.contains(from));
        let raw = text.replacen(from, to, 1);
        assert!(matches!(read(raw.as_bytes()), Err(Invalid::Content(_))), "{to:?} was taken");
    }
    assert!(matches!(read(format!("{text}{{}}").as_bytes()), Err(Invalid::Content(_))), "something after the document");
}

#[test]
fn every_field_of_a_package_is_checked() {
    type Change = fn(&mut Value);
    let wrong: [(&str, Change); 18] = [
        ("add-on twice", |d| { let a = d["addons"][0].clone(); d["addons"].as_array_mut().unwrap().push(a); }),
        ("no add-on", |d| d["addons"] = json!([])),
        ("target twice", |d| { let p = d["addons"][0]["packages"][0].clone(); d["addons"][0]["packages"].as_array_mut().unwrap().push(p); }),
        ("no package", |d| d["addons"][0]["packages"] = json!([])),
        ("a path as version", |d| d["addons"][0]["version"] = json!("../1.0.0")),
        ("a test version", |d| d["addons"][0]["version"] = json!("1.0.0-beta.1")),
        ("a leading zero", |d| d["addons"][0]["version"] = json!("1.0.01")),
        ("a test version as min_app", |d| d["addons"][0]["min_app"] = json!("1.1.0-beta.1")),
        ("an app without add-ons", |d| d["addons"][0]["min_app"] = json!("1.0.2")),
        ("another target", |d| d["addons"][0]["packages"][0]["target"] = json!("linux-x86_64")),
        ("no host", |d| d["addons"][0]["packages"][0]["hosts"] = json!([])),
        ("an unknown host", |d| d["addons"][0]["packages"][0]["hosts"] = json!(["baseos", "other"])),
        ("hosts out of order", |d| d["addons"][0]["packages"][0]["hosts"] = json!(["brick", "baseos"])),
        ("empty", |d| d["addons"][0]["packages"][0]["size"] = json!(0)),
        ("over 16 MiB", |d| d["addons"][0]["packages"][0]["size"] = json!((16 << 20) + 1)),
        ("over 48 MiB unpacked", |d| d["addons"][0]["packages"][0]["payload"] = json!((48 << 20) + 1)),
        ("a short hash", |d| d["addons"][0]["packages"][0]["sha256"] = json!("abc")),
        ("offers what it blocks", |d| { let m = d["addons"][0]["packages"][0]["manifest_sha256"].clone(); d["revoked"] = json!([m]); }),
    ];
    for (what, change) in wrong {
        assert!(matches!(with(change), Err(Invalid::Content(_))), "{what} was taken");
    }
}

#[test]
fn an_add_on_of_a_later_app_is_passed_over() {
    let list = with(|d| d["addons"].as_array_mut().unwrap().insert(0, json!({"id": "something-new", "words": ["we", "don't", "know"]}))).unwrap();
    assert_eq!(list.packages.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), [POCKET_MEDIA]);
}

#[test]
fn a_list_blocks_64_versions_and_not_one_more() {
    let blocked = |n: usize| (0..n).map(|i| hash(&i.to_string())).collect::<Vec<_>>();
    assert_eq!(with(|d| d["revoked"] = json!(blocked(64))).unwrap().revoked.len(), 64);
    assert!(matches!(with(|d| d["revoked"] = json!(blocked(65))), Err(Invalid::Content(_))));
    let twice = [hash("x"), hash("x")];
    assert!(matches!(with(|d| d["revoked"] = json!(twice)), Err(Invalid::Content(_))));
}

/// The package that asks for 1.1.0 is the one the 1.1.0 test builds are tried with.
#[test]
fn a_test_build_of_a_release_counts_as_that_release() {
    let min = Version(1, 1, 0);
    for app in ["1.1.0", "1.1.0-beta.1", "1.1.0-rc.1", "1.1.0+build.5", "1.1.1-beta.1", "1.2.0", "2.0.0", "1.10.0"] {
        assert!(app_is_new_enough(app, min), "{app} was refused");
    }
    for app in ["1.0.2", "1.0.99", "1.0.2-beta.9", "0.12.1", "1.1", "1.1.0.1", "", "beta", "-1.1.0", "v1.1.0", "1.1.0beta"] {
        assert!(!app_is_new_enough(app, min), "{app:?} was taken");
    }
    assert!(!app_is_new_enough("1.1.0-beta.1", Version(1, 1, 1)), "a test build is no later release");
}

#[test]
fn an_offer_says_why_it_is_not_for_this_handheld() {
    let needs = SignedList::read(LIST, LIST_SIG, &key()).unwrap().list.packages.remove(0).needs;
    assert_eq!(needs.check("1.1.0-beta.1", "baseos"), Ok(()));
    assert_eq!(needs.check("1.0.2", "baseos"), Err(Unfit::App));
    assert_eq!(needs.check("1.1.0", "brick"), Err(Unfit::Host), "not on the list's hosts");
    // A list for a later engine still counts, or this app would never hear what it blocks.
    let later = with(|d| d["addons"][0]["engine_abi"] = json!(2)).unwrap();
    assert_eq!(later.packages[0].needs.check("1.1.0", "baseos"), Err(Unfit::Engine));
}

/// The list reader players of 1.1.0-beta.1 have.
#[allow(dead_code)]
#[path = "../../tests/fixtures/addons/beta1_catalog.rs"]
mod beta1;

/// The next signed list names every name a released system goes by. The reader already out takes it, and would refuse
/// all of it over a name of PaperPlaneOS's or dArkOS's own.
#[cfg(target_os = "linux")]
#[test]
fn beta_1_reads_a_list_for_every_system() {
    use crate::addons::loader::package_host;
    let names = ["baseos", "brick", "rocknix", "darkos", "paperplane"].map(package_host);
    let hosts: Vec<&str> = HOSTS.into_iter().filter(|h| names.contains(h)).collect();
    let naming = |hosts: Value| changed(LIST, |d| d["addons"][0]["packages"][0]["hosts"] = hosts);
    let read = |raw: Vec<u8>| beta1::SignedList::read(&raw, &sign(&raw), &key()).map(|l| l.list);
    assert_eq!(read(naming(json!(hosts))).unwrap().packages[0].needs.hosts, ["baseos", "brick", "rocknix"]);
    for own in ["paperplane", "darkos"] {
        assert!(read(naming(json!(["baseos", own]))).is_err(), "{own}");
    }
}
