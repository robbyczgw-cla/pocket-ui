use super::super::catalog::{Package, SignedList};
use super::super::testkit::{changed, hash, key, sign, LIST, LIST_SIG, MANIFEST, MANIFEST_SIG};
use super::*;
use serde_json::{json, Value};

fn with(change: impl FnOnce(&mut Value)) -> Result<Manifest, Invalid> {
    let raw = changed(MANIFEST, change);
    Manifest::read(&raw, &sign(&raw), &key())
}

fn offered() -> Package {
    SignedList::read(LIST, LIST_SIG, &key()).unwrap().list.packages.remove(0)
}

/// The manifest is the finished engine package's own, byte for byte.
#[test]
fn the_proof_names_the_engine_it_was_signed_for() {
    let proof = engine_for_app(MANIFEST, MANIFEST_SIG, &key(), "1.1.0").unwrap();
    assert_eq!(proof, EngineProof {
        size: 4_748_752,
        sha256: "22b825b1816c33c98c53a0f7dbe982228529464113195251dd172ae4bb68753c".into(),
        abi: 1,
        version: Version(1, 0, 0),
        target: "linux-aarch64-glibc2.17".into(),
    });
}

#[test]
fn no_engine_without_our_signature_over_this_manifest() {
    let refused = |raw: &[u8], sig: &[u8], key: &[u8; 32]| engine_for_app(raw, sig, key, "1.1.0").unwrap_err();
    // One digit of the engine's hash.
    let text = std::str::from_utf8(MANIFEST).unwrap().replacen("22b825b1", "22b825b2", 1);
    assert_eq!(refused(text.as_bytes(), MANIFEST_SIG, &key()), NoEngine::Invalid(Invalid::Signature));
    assert_eq!(refused(MANIFEST, MANIFEST_SIG, &crate::signed_data::PUBLIC_KEY), NoEngine::Invalid(Invalid::Signature));
    assert_eq!(refused(MANIFEST, b"", &key()), NoEngine::Invalid(Invalid::Size));
    assert_eq!(refused(MANIFEST, &[b'A'; 257], &key()), NoEngine::Invalid(Invalid::Size));
    // The list is signed by us too.
    assert_eq!(refused(LIST, LIST_SIG, &key()), NoEngine::Invalid(Invalid::Schema));
}

#[test]
fn no_engine_for_an_app_or_an_interface_it_was_not_made_for() {
    let ask = |raw: &[u8], app: &str| engine_for_app(raw, &sign(raw), &key(), app);
    assert!(ask(MANIFEST, "1.1.0-beta.1").is_ok(), "the test build of the release it asks for");
    assert_eq!(ask(MANIFEST, "1.0.2"), Err(NoEngine::Unfit(Unfit::App)));
    let later = changed(MANIFEST, |d| d["engine_abi"] = json!(2));
    assert_eq!(ask(&later, "1.1.0"), Err(NoEngine::Unfit(Unfit::Engine)));
    // What the loading process calls answers for the version this app was built as.
    assert_eq!(engine_from_proof(MANIFEST, MANIFEST_SIG, &key()), ask(MANIFEST, crate::update::app_version()));
}

#[test]
fn the_files_are_the_nine_we_know_and_nothing_else() {
    assert_eq!(Manifest::read(MANIFEST, MANIFEST_SIG, &key()).unwrap().files.iter().map(|f| f.name).collect::<Vec<_>>(), FILES);
    type Change = fn(&mut Vec<Value>);
    let wrong: [(&str, Change); 6] = [
        ("one missing", |f| { f.remove(4); }),
        ("one more", |f| f.push(json!({"name": "zz.sh", "size": 1, "sha256": "0".repeat(64)}))),
        ("a way out of the folder", |f| f[8]["name"] = json!("../selftest.mkv")),
        ("another case", |f| f[8]["name"] = json!("SELFTEST.mkv")),
        ("another order", |f| f.swap(0, 1)),
        ("an engine over 24 MiB", |f| f[7]["size"] = json!((24 << 20) + 1)),
    ];
    for (what, change) in wrong {
        let read = with(|d| change(d["files"].as_array_mut().unwrap()));
        assert!(matches!(read, Err(Invalid::Content(_))), "{what} was taken");
    }
    let too_big = with(|d| { for f in [0, 8] { d["files"][f]["size"] = json!(24 << 20); } });
    assert!(matches!(too_big, Err(Invalid::Content(_))), "over 48 MiB together");
}

#[test]
fn list_and_manifest_have_to_say_the_same() {
    let manifest = Manifest::read(MANIFEST, MANIFEST_SIG, &key()).unwrap();
    assert_eq!(manifest.belongs_to(&offered()), Ok(()));
    let changes: [fn(&mut Package); 6] = [
        |p| p.manifest_sha256 = hash("another"),
        |p| p.version = Version(1, 0, 1),
        |p| p.needs.min_app = Version(1, 2, 0),
        |p| p.needs.engine_abi = 2,
        |p| p.needs.hosts.push("brick".into()),
        |p| p.payload += 1,
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut other = offered();
        change(&mut other);
        assert!(manifest.belongs_to(&other).is_err(), "change {i} went unseen");
    }
}
