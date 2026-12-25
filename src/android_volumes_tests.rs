use super::*;
use crate::testutil::TestDir;

fn dirs(root: &Path, list: &[&str]) {
    for d in list {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
}

#[test]
fn a_card_android_reports_is_used_where_storage_can_t_be_listed_whatever_its_name() {
    let t = TestDir::new("volumes-reported");
    // A /storage that lists nothing (a phone that refuses the listing reads the same: no entries).
    let storage = t.join("no-listing");
    dirs(&t, &["storage/1234-ABCD", "storage/SDCARD1", "mnt/ext/Samsung Card"]);
    let found = merged(&storage, &[t.join("storage/1234-ABCD"), t.join("storage/SDCARD1"), t.join("mnt/ext/Samsung Card")]);
    assert_eq!(found, [t.join("mnt/ext/Samsung Card"), t.join("storage/1234-ABCD"), t.join("storage/SDCARD1")]);
    assert!(merged(&storage, &[]).is_empty(), "nothing reported, nothing listed");
}

#[test]
fn a_card_both_listed_and_reported_stands_there_once_and_under_storage() {
    let t = TestDir::new("volumes-once");
    dirs(&t, &["storage/1234-ABCD", "storage/SDCARD1", "storage/emulated/0", "storage/self", "media_rw/1234-ABCD", "media_rw/SDCARD1"]);
    let storage = t.join("storage");
    let reported = [t.join("media_rw/SDCARD1"), t.join("media_rw/1234-ABCD"), storage.join("SDCARD1"), storage.join("1234-ABCD"), storage.join("emulated"), storage.join("self")];
    assert_eq!(merged(&storage, &reported), [storage.join("1234-ABCD"), storage.join("SDCARD1")]);
    // A plain name in the listing alone is no card: only Android's word makes it one.
    assert_eq!(merged(&storage, &[]), [storage.join("1234-ABCD")]);
}

#[test]
fn rocknix_s_partition_stays_rocknix_s_when_android_reports_it() {
    let t = TestDir::new("volumes-rocknix");
    let long = "416aa52f-5e6c-43bf-a961-0131731c1bef";
    dirs(&t, &[&format!("storage/{long}/.config/system"), "storage/STORAGE/.config/system", "elsewhere/STORAGE2/.config", "elsewhere/STORAGE2/.update", "storage/GAMES/.config/otherapp"]);
    let storage = t.join("storage");
    let reported = [storage.join(long), storage.join("STORAGE"), t.join("elsewhere/STORAGE2"), storage.join("GAMES")];
    assert_eq!(merged(&storage, &reported), [storage.join("GAMES")], "another app's .config makes no card ROCKNIX's");
}

#[test]
fn a_link_a_file_or_a_card_that_is_gone_is_no_card() {
    let t = TestDir::new("volumes-links");
    dirs(&t, &["outside/CARD", "storage"]);
    std::fs::write(t.join("storage/FILE"), "x").unwrap();
    std::os::unix::fs::symlink(t.join("outside/CARD"), t.join("storage/LINK")).unwrap();
    std::os::unix::fs::symlink(t.join("outside"), t.join("way")).unwrap();
    let reported = [t.join("storage/FILE"), t.join("storage/LINK"), t.join("way/CARD"), t.join("storage/GONE")];
    assert!(reported.iter().all(|r| !usable(r)), "{reported:?}");
    assert!(merged(&t.join("storage"), &reported).is_empty());
    assert!(usable(&t.join("outside/CARD")));
}

#[test]
fn names_and_paths_that_leave_the_card_are_refused() {
    for good in ["1234-ABCD", "SDCARD1", "Samsung Card", "0123456789ABCDEF", "Карта"] {
        assert!(name_ok(good) && id_ok(good), "{good}");
    }
    for bad in ["", ".", "..", ".hidden", "a/b", "a\\b", "a\nb", "a\0b", " card", "card ", "emulated", "Self"] {
        assert!(!name_ok(bad), "{bad:?}");
    }
    for good in ["/storage/1234-ABCD", "/mnt/media_rw/SDCARD1", "/mnt/ext_sd", "/storage/Samsung Card"] {
        assert_eq!(safe_root(good), Some(PathBuf::from(good)), "{good}");
    }
    for bad in [
        "", "/", "storage/CARD", "/storage", "/storage/", "/mnt", "/mnt/media_rw", "/storage/CARD/", "/storage//CARD", "/storage/./CARD", "/storage/../data/x", "/storage/CARD/..",
        "/storage/emulated/0", "/storage/self/primary", "/sdcard", "/mnt/sdcard", "/data/user/0/app", "/storage/CA\nRD", "/storage/.hidden", "../../data",
    ] {
        assert!(safe_root(bad).is_none() && !id_ok(bad), "{bad:?}");
    }
    assert_eq!(parse("/storage/A\n\n/storage/../x\n/storage/A\n/mnt/ext/B\n"), [PathBuf::from("/storage/A"), PathBuf::from("/mnt/ext/B")]);
}

#[test]
fn a_saved_id_leads_back_to_the_same_root() {
    let storage = Path::new("/storage");
    for (root, want) in [("/storage/SDCARD1", "SDCARD1"), ("/mnt/ext/SDCARD1", "/mnt/ext/SDCARD1")] {
        let id = id(storage, Path::new(root)).unwrap();
        assert_eq!((id.as_str(), storage.join(&id)), (want, PathBuf::from(root)));
    }
}

#[test]
fn a_game_on_a_reported_card_outside_storage_has_its_document() {
    let t = TestDir::new("volumes-split");
    let root = t.join("mnt/LABEL");
    remember(std::slice::from_ref(&root));
    let game = root.join("ROMs/gba/x.gba");
    assert_eq!(split(&game), Some(("LABEL".into(), "ROMs/gba/x.gba".into())));
    assert_eq!(crate::android_handheld::document_id(&game).as_deref(), Some("LABEL:ROMs/gba/x.gba"));
    assert_eq!(root_named("LABEL"), Some(root));
    assert_eq!(split(Path::new("/elsewhere/x.gba")), None);
}
