use super::*;
use crate::screenscraper::Face;
use crate::testutil::TestDir;

/// A data folder and a `/storage` with one card in it, as Android's handheld view sees them.
struct Handheld {
    _dir: TestDir,
    data: PathBuf,
    storage: PathBuf,
    card: PathBuf,
}

impl Handheld {
    fn new(label: &str) -> Handheld {
        let dir = TestDir::new(label);
        let (data, storage) = (dir.join("files/handheld"), dir.join("storage"));
        let card = storage.join("1A2B-3C4D");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&card).unwrap();
        Handheld { data, storage, card, _dir: dir }
    }

    fn media(&self) -> PathBuf {
        self.card.join(CARD_FOLDER)
    }

    /// The card is taken out: Android takes its folder under /storage away.
    fn eject(&self) -> PathBuf {
        let away = self.storage.with_file_name("ejected");
        std::fs::rename(&self.card, &away).unwrap();
        recheck(&self.data);
        away
    }

    fn insert(&self, away: &Path) {
        std::fs::rename(away, &self.card).unwrap();
        recheck(&self.data);
    }
}

impl Drop for Handheld {
    fn drop(&mut self) {
        use_internal(&self.data);
    }
}

fn png(seed: u8, len: usize) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
    v.extend((0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)));
    v
}

fn put(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

/// Every file under `root`, by its path inside it, with its bytes.
fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let t = e.file_type().unwrap();
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                out.push((e.path().strip_prefix(root).unwrap().to_path_buf(), std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out.sort();
    out
}

/// A library's worth of artwork in the data folder, beside the saves, settings and the ScreenScraper login that must stay.
fn fill(data: &Path) -> Vec<PathBuf> {
    let rom = Path::new("/roms/gba/Advance Wars (USA).gba");
    let mut art = vec![
        crate::covers::cover_path(data, "gba", rom),
        crate::game_pictures::path(data, crate::game_pictures::Kind::Snap, "gba", rom),
        crate::game_pictures::path(data, crate::game_pictures::Kind::Title, "gba", rom),
        crate::covers::custom::path(data, "gba", rom),
        crate::screenscraper::manual::dir_of(data, "gba", rom, "us").join("001.jpg"),
        crate::media_place::dir(data).join("covers/gba/.missing"),
        crate::media::system_spine::own_path(data, "gba"),
        crate::media::system_spine::cache_path(data, "gba"),
    ];
    art.extend(Face::ALL.iter().map(|f| crate::screenscraper::path(data, *f, "gba", rom)));
    art.sort();
    art.dedup();
    for (i, p) in art.iter().enumerate() {
        put(p, &png(i as u8, 3000 + i * 17));
    }
    put(&data.join("saves/gba/Advance Wars (USA).srm"), b"battery save");
    put(&data.join("states/gba/Advance Wars (USA).state1"), b"state");
    put(&data.join("settings.json"), b"{}");
    crate::screenscraper::save_login(data, &crate::screenscraper::Login { user: "player".into(), password: "pw".into() }).unwrap();
    art
}

const KEEP: [&str; 3] = ["saves/gba/Advance Wars (USA).srm", "states/gba/Advance Wars (USA).state1", "settings.json"];

#[test]
fn a_data_folder_nobody_chose_a_card_for_keeps_its_artwork_where_it_always_was() {
    let h = Handheld::new("media-linux");
    assert_eq!(dir(&h.data), h.data);
    assert_eq!(state(&h.data), State::Internal);
    assert!(writable(&h.data));
    let rom = Path::new("/roms/snes/Zelda.sfc");
    assert_eq!(crate::covers::cover_path(&h.data, "snes", rom), h.data.join("covers/snes/Zelda.png"));
    assert_eq!(crate::screenscraper::manual::game_dir(&h.data, "snes", rom), h.data.join("manuals/snes/Zelda"));
}

#[test]
fn with_the_card_chosen_every_picture_and_manual_lives_on_it_and_saves_settings_and_login_stay_inside() {
    let h = Handheld::new("media-card");
    Prefs { card: Some("1A2B-3C4D".into()) }.save(&h.data).unwrap();
    activate(&h.data, &h.storage);
    let art = fill(&h.data);
    for p in &art {
        assert!(p.starts_with(h.media()), "{} is on the card", p.display());
        assert!(p.is_file());
    }
    // What a player sees: the shelf finds the box art, the custom cover wins, the manual's page and the map are there.
    let rom = Path::new("/roms/gba/Advance Wars (USA).gba");
    let shown = crate::covers::active_cover_path(&h.data, "gba", rom);
    assert!(shown.starts_with(h.media()) && shown.is_file(), "the custom cover on the card is the one shown");
    assert!(crate::screenscraper::existing(&h.data, Face::BoxBack, "gba", rom).is_some_and(|p| p.starts_with(h.media())));
    assert!(h.media().join("covers/gba/.missing").is_file(), "the list of games without box art is the card's");
    // Nothing of the artwork in internal storage; the rest all there.
    for folder in folders() {
        assert!(!h.data.join(folder).exists(), "no {folder} folder inside");
    }
    for keep in KEEP {
        assert!(h.data.join(keep).is_file(), "{keep} stays inside");
    }
    assert!(crate::screenscraper::login(&h.data).is_some() && h.data.join("screenscraper").is_dir(), "the login stays inside");
}

#[test]
fn a_card_taken_out_shows_placeholders_writes_nothing_inside_and_its_covers_come_back_with_it() {
    let h = Handheld::new("media-eject");
    use_card(&h.data, &h.card);
    let rom = Path::new("/roms/gba/Metroid Fusion.gba");
    let cover = crate::covers::cover_path(&h.data, "gba", rom);
    put(&cover, &png(1, 500));
    crate::covers::custom::apply(&h.data, "gba", rom, Some(&png(2, 400))).unwrap();
    assert!(crate::covers::active_cover_path(&h.data, "gba", rom).is_file());

    let away = h.eject();
    assert_eq!(state(&h.data), State::Card { media: h.media(), here: false });
    assert!(!writable(&h.data), "no download while the card is out");
    // The shelf asks and finds nothing: its placeholder, no crash, no error.
    assert!(!crate::covers::active_cover_path(&h.data, "gba", rom).exists());
    assert!(crate::covers::custom::existing(&h.data, "gba", rom).is_none());
    assert!(crate::screenscraper::existing(&h.data, Face::Cover, "gba", rom).is_none());
    assert!(crate::covers::listed_missing(&h.data, "gba").is_empty());
    // A write is refused, and lands nowhere inside.
    assert!(crate::covers::custom::apply(&h.data, "gba", rom, Some(&png(3, 400))).is_err());
    let target = crate::game_pictures::path(&h.data, crate::game_pictures::Kind::Snap, "gba", rom);
    assert!(std::fs::create_dir_all(target.parent().unwrap()).is_err(), "no folder can be made for a download");
    for folder in folders() {
        assert!(!h.data.join(folder).exists(), "nothing of {folder} inside");
    }
    let run = crate::game_pictures::run_until(&NoServer, &h.data, &[("gba".into(), rom.into())], None, |_, _, _| {}, || false);
    assert!(run.unreachable && run.covers_looked_up.is_empty(), "the automatic download doesn't run");

    h.insert(&away);
    assert!(writable(&h.data));
    assert_eq!(std::fs::read(crate::covers::active_cover_path(&h.data, "gba", rom)).unwrap(), png(2, 400), "the card's cover shows again");
    assert_eq!(std::fs::read(&cover).unwrap(), png(1, 500));
}

/// A collection that is never asked (the run must not get that far).
struct NoServer;

impl crate::game_pictures::Remote for NoServer {
    fn index(&self, _: &str, _: crate::game_pictures::Kind) -> Vec<String> {
        panic!("asked the collection while the card is out")
    }
    fn download(&self, _: &str, _: crate::game_pictures::Kind, _: &str, _: &Path) -> crate::game_pictures::Fetched {
        panic!("downloaded while the card is out")
    }
    fn available(&self, _: &str, _: crate::game_pictures::Kind, _: &str, _: &Path) -> bool {
        panic!("asked the collection while the card is out")
    }
}

#[test]
fn moving_to_the_card_copies_every_picture_checks_it_and_only_then_frees_internal_storage() {
    let h = Handheld::new("media-move");
    let art = fill(&h.data);
    let before = tree(&h.data);
    let media = prepare_card(&h.card).unwrap();
    let seen = std::cell::Cell::new((0, 0));
    let moved = move_media(&h.data, &media, &|done, all| seen.set((done, all)), &|| false).unwrap();
    assert_eq!(moved.files.len(), art.len());
    assert_eq!(seen.get().0, seen.get().1, "progress reaches the end");
    // Copied, not yet removed: the switch comes first.
    assert_eq!(tree(&h.data), before, "nothing inside is touched before the switch");
    use_card(&h.data, &h.card);
    let freed = remove_moved(&h.data, &media, &moved);
    assert_eq!(freed, moved.bytes);
    for (rel, bytes) in before.iter().filter(|(rel, _)| folders().iter().any(|f| rel.starts_with(f))) {
        assert_eq!(&std::fs::read(media.join(rel)).unwrap(), bytes, "{} on the card", rel.display());
    }
    for folder in folders() {
        assert!(!h.data.join(folder).exists(), "{folder} gone from inside, empty folders too");
    }
    for keep in KEEP {
        assert!(h.data.join(keep).is_file(), "{keep} stays inside");
    }
    assert!(crate::screenscraper::login(&h.data).is_some());
    let rom = Path::new("/roms/gba/Advance Wars (USA).gba");
    assert!(crate::covers::active_cover_path(&h.data, "gba", rom).is_file(), "the shelf finds it on the card");

    // And back: the card's folder goes when it is empty.
    let back = move_media(&media, &h.data, &|_, _| {}, &|| false).unwrap();
    use_internal(&h.data);
    remove_moved(&media, &h.data, &back);
    tidy_card(&media);
    assert_eq!(tree(&h.data), before, "everything inside again, byte for byte");
    assert!(!media.exists(), "nothing of pocket-ui left on the card");
    assert!(h.card.is_dir(), "the card itself stays");
}

#[test]
fn a_refused_write_or_a_stop_leaves_the_artwork_where_it_was_and_takes_its_copies_away() {
    let h = Handheld::new("media-fail");
    fill(&h.data);
    put(&h.card.join("roms/gba/Advance Wars (USA).gba"), b"the player's game");
    let (before, card_before) = (tree(&h.data), tree(&h.card));
    let media = h.card.join(CARD_FOLDER);

    fail_copy_after(3);
    let failed = move_media(&h.data, &media, &|_, _| {}, &|| false);
    fail_copy_after(usize::MAX);
    assert!(matches!(failed, Err(MoveError::Failed(_))), "{failed:?}");
    assert_eq!(tree(&h.data), before, "the artwork inside is whole");
    assert_eq!(tree(&h.card), card_before, "the card as it was: no copies, no folders, the player's game untouched");
    assert!(!media.exists());

    let asked = std::cell::Cell::new(0);
    let stopped = move_media(&h.data, &media, &|_, _| {}, &|| {
        asked.set(asked.get() + 1);
        asked.get() > 2
    });
    assert_eq!(stopped, Err(MoveError::Stopped));
    assert_eq!(tree(&h.data), before);
    assert_eq!(tree(&h.card), card_before);
}

#[test]
fn too_little_room_on_the_card_moves_nothing() {
    let h = Handheld::new("media-room");
    fill(&h.data);
    let before = tree(&h.data);
    let (_, total) = inventory(&h.data).unwrap();
    FREE_ROOM.set(Some(total + RESERVE - 1));
    let refused = move_media(&h.data, &h.card.join(CARD_FOLDER), &|_, _| {}, &|| false);
    FREE_ROOM.set(None);
    assert_eq!(refused, Err(MoveError::NoRoom { need: total + RESERVE, free: total + RESERVE - 1 }));
    assert_eq!(tree(&h.data), before);
    assert!(tree(&h.card).is_empty() && !h.card.join(CARD_FOLDER).exists());
}

#[test]
fn links_are_never_followed_copied_or_removed() {
    let h = Handheld::new("media-links");
    let outside = h.storage.join("emulated-0/DCIM");
    put(&outside.join("photo.png"), b"a holiday photo");
    put(&h.data.join("covers/gba/Real.png"), &png(9, 100));
    std::os::unix::fs::symlink(outside.join("photo.png"), h.data.join("covers/gba/Linked.png")).unwrap();
    std::os::unix::fs::symlink(&outside, h.data.join("snaps")).unwrap();
    let media = prepare_card(&h.card).unwrap();
    let moved = move_media(&h.data, &media, &|_, _| {}, &|| false).unwrap();
    assert_eq!(moved.files, vec![PathBuf::from("covers/gba/Real.png")], "only the real picture");
    remove_moved(&h.data, &media, &moved);
    assert_eq!(std::fs::read(outside.join("photo.png")).unwrap(), b"a holiday photo");
    assert!(h.data.join("covers/gba/Linked.png").symlink_metadata().is_ok() && h.data.join("snaps").symlink_metadata().is_ok(), "the links stay as they were");

    // A link planted in the target is never written through.
    let elsewhere = h.storage.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let card2 = h.storage.join("5E6F-7A8B");
    let media2 = card2.join(CARD_FOLDER);
    std::fs::create_dir_all(&media2).unwrap();
    std::os::unix::fs::symlink(&elsewhere, media2.join("covers")).unwrap();
    put(&h.data.join("covers/gba/Other.png"), &png(4, 100));
    assert!(matches!(move_media(&h.data, &media2, &|_, _| {}, &|| false), Err(MoveError::Failed(_))));
    assert!(tree(&elsewhere).is_empty(), "nothing written behind the link");
    // A card's folder that is a link is no card: nothing found, nothing written.
    let card3 = h.storage.join("9C0D-1E2F");
    std::fs::create_dir_all(&card3).unwrap();
    std::os::unix::fs::symlink(&elsewhere, card3.join(CARD_FOLDER)).unwrap();
    use_card(&h.data, &card3);
    assert!(!writable(&h.data));
    assert!(!dir(&h.data).starts_with(&elsewhere));
    assert!(prepare_card(&card3).is_err());
    // The same folder, or one inside the other, is refused outright.
    assert_eq!(move_media(&h.data, &h.data, &|_, _| {}, &|| false), Err(MoveError::Unsafe));
    assert_eq!(move_media(&h.data, &h.data.join("covers"), &|_, _| {}, &|| false), Err(MoveError::Unsafe));
}

#[test]
fn the_saved_choice_is_a_volume_name_never_a_path() {
    let h = Handheld::new("media-prefs");
    for bad in ["../../data", "/storage/emulated/0", "1A2B-3C4D/../x", "", "emulated", "self", "..", "SD/CARD", "/storage/../data/x", "/storage/CARD/", "/data/user/0", "/sdcard", "SD\nCARD"] {
        std::fs::write(h.data.join(PREFS_FILE), format!(r#"{{"card":{bad:?}}}"#)).unwrap();
        assert_eq!(Prefs::load(&h.data).card, None, "{bad}");
        activate(&h.data, &h.storage);
        assert_eq!(dir(&h.data), h.data);
    }
    std::fs::write(h.data.join(PREFS_FILE), "not json").unwrap();
    assert_eq!(Prefs::load(&h.data), Prefs::default());
}

#[test]
fn only_removable_cards_are_offered() {
    let h = Handheld::new("media-cards");
    std::fs::create_dir_all(h.storage.join("emulated/0")).unwrap();
    std::os::unix::fs::symlink(h.storage.join("emulated/0"), h.storage.join("self")).unwrap();
    std::os::unix::fs::symlink(&h.card, h.storage.join("0000-1111")).unwrap();
    let rocknix = h.storage.join("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0");
    std::fs::create_dir_all(rocknix.join(".config/system")).unwrap();
    let ext4 = h.storage.join("1234567890abcdef");
    std::fs::create_dir_all(&ext4).unwrap();
    let ids: Vec<String> = cards(&h.storage).into_iter().map(|c| c.id).collect();
    assert_eq!(ids, ["1234567890abcdef", "1A2B-3C4D"]);
}

/// A phone whose /storage can't be listed, a card under a label and one mounted elsewhere: Android names them, and the
/// choice is kept, found again at the next start, and survives the card being out.
#[test]
fn a_card_android_reports_holds_the_artwork_wherever_it_is_mounted() {
    let h = Handheld::new("media-reported");
    let label = h.storage.join("SDCARD1");
    let elsewhere = h.storage.with_file_name("mnt").join("Samsung Card");
    std::fs::create_dir_all(&label).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    // The folder that can't be listed: nothing in it for the App, while the cards' own folders read fine.
    let closed = h.storage.with_file_name("closed");
    assert!(cards_with(&closed, &[]).is_empty());
    assert_eq!(cards_with(&closed, std::slice::from_ref(&h.card)).into_iter().map(|c| c.root).collect::<Vec<_>>(), [h.card.clone()]);

    let found = cards_with(&h.storage, &[label.clone(), elsewhere.clone()]);
    let outside = elsewhere.to_str().unwrap().to_string();
    let mut ids: Vec<&str> = found.iter().map(|c| c.id.as_str()).collect();
    ids.sort_unstable();
    let mut want = ["1A2B-3C4D", "SDCARD1", outside.as_str()];
    want.sort_unstable();
    assert_eq!(ids, want);
    for card in found {
        put(&h.data.join("covers/gba/A.png"), &png(1, 300));
        move_media(&h.data, &card.root.join(CARD_FOLDER), &|_, _| {}, &|| false).unwrap();
        Prefs { card: Some(card.id.clone()) }.save(&h.data).unwrap();
        assert_eq!(activate(&h.data, &h.storage).card, Some(card.id.clone()));
        assert_eq!(state(&h.data), State::Card { media: card.root.join(CARD_FOLDER), here: true });
        assert_eq!(std::fs::read(dir(&h.data).join("covers/gba/A.png")).unwrap(), png(1, 300));
        let away = h.storage.with_file_name("away");
        std::fs::rename(&card.root, &away).unwrap();
        recheck(&h.data);
        assert!(!writable(&h.data) && matches!(state(&h.data), State::Card { here: false, .. }), "{}", card.id);
        std::fs::rename(&away, &card.root).unwrap();
        recheck(&h.data);
        assert!(writable(&h.data));
        use_internal(&h.data);
    }
}

#[test]
fn every_downloader_s_folder_moves_with_the_artwork() {
    let h = Handheld::new("media-folders");
    use_card(&h.data, &h.card);
    let rom = Path::new("/roms/psx/Game.chd");
    for folder in crate::romm_shelf::art_folders() {
        assert!(folders().contains(&folder), "{folder} is artwork");
    }
    let mut paths: Vec<PathBuf> = crate::romm_shelf::art_paths(&h.data, "psx", rom);
    paths.push(crate::screenscraper::manual::game_dir(&h.data, "psx", rom));
    for p in paths {
        let rel = p.strip_prefix(h.media()).unwrap_or_else(|_| panic!("{} is on the card", p.display()));
        let top = rel.components().next().unwrap().as_os_str().to_str().unwrap();
        assert!(folders().contains(&top), "{top} is moved");
    }
}

/// An older copy of a picture on the card is replaced only by a rename once the new copy is whole: a write the card
/// refuses (full, a FUSE error, a stop) leaves the older copy byte for byte. Red before: the older copy was removed
/// first, then the copy failed, and the card had neither.
#[test]
fn an_older_copy_on_the_card_stays_whole_when_its_replacement_fails() {
    let h = Handheld::new("media-replace");
    let rom = Path::new("/roms/gba/Golden Sun.gba");
    let cover = crate::covers::cover_path(&h.data, "gba", rom);
    put(&cover, &png(7, 900));
    let media = prepare_card(&h.card).unwrap();
    let older = media.join(cover.strip_prefix(&h.data).unwrap());
    put(&older, &png(3, 500));

    fail_copy_after(0);
    let failed = move_media(&h.data, &media, &|_, _| {}, &|| false);
    fail_copy_after(usize::MAX);
    assert!(matches!(failed, Err(MoveError::Failed(_))), "{failed:?}");
    assert_eq!(std::fs::read(&older).unwrap(), png(3, 500), "the older copy is untouched");
    assert_eq!(std::fs::read(&cover).unwrap(), png(7, 900));
    assert!(tree(&media).iter().all(|(rel, _)| !rel.to_string_lossy().ends_with(".media-part")), "no part left");

    // A part left by an earlier cut-off move is taken away; the replacement then lands whole.
    put(&older.with_extension("png.media-part"), b"half");
    let moved = move_media(&h.data, &media, &|_, _| {}, &|| false).unwrap();
    assert_eq!(moved.files.len(), 1);
    assert_eq!(std::fs::read(&older).unwrap(), png(7, 900), "the one in use replaced it");
    assert!(!older.with_extension("png.media-part").exists());
}

/// No original goes before the copies' folders are on the card: a folder sync the card refuses (EIO) fails the move and
/// takes its copies away, and the saved choice reports a refused sync too. Red before: folder syncs were made only for
/// new folders and their errors dropped, so the move counted as done.
#[test]
fn a_refused_folder_sync_fails_the_move_and_the_choice() {
    let h = Handheld::new("media-dirsync");
    fill(&h.data);
    let before = tree(&h.data);
    let media = prepare_card(&h.card).unwrap();
    let card_before = tree(&h.card);
    crate::fsutil::dir_syncs_fail(true);
    let failed = move_media(&h.data, &media, &|_, _| {}, &|| false);
    let kept = Prefs { card: Some("1A2B-3C4D".into()) }.save(&h.data);
    crate::fsutil::dir_syncs_fail(false);
    assert!(matches!(failed, Err(MoveError::Failed(_))), "{failed:?}");
    assert!(kept.is_err(), "a choice whose folder can't be synced is not kept");
    assert_eq!(tree(&h.card), card_before, "the copies went again");
    let mut now = tree(&h.data);
    now.retain(|(rel, _)| rel != Path::new(PREFS_FILE));
    assert_eq!(now, before, "the artwork inside is whole");
    assert!(move_media(&h.data, &media, &|_, _| {}, &|| false).is_ok(), "and with a working card it moves");
}

/// A place that can't be read whole is never taken for a smaller library: a folder that can't be listed (EIO), a card
/// taken out (its folder gone) or the missing card's stand-in path fail the move before anything is copied. Red before:
/// the listing skipped what it couldn't read, so a move "succeeded" with part of the artwork (or none) and the place
/// switched.
#[test]
fn a_source_that_cannot_be_read_fails_the_move_before_anything_is_copied() {
    let h = Handheld::new("media-unreadable");
    fill(&h.data);
    let before = tree(&h.data);
    let media = h.card.join(CARD_FOLDER);
    LIST_FAILS.with_borrow_mut(|f| *f = Some(PathBuf::from("covers/gba")));
    let listed = inventory(&h.data);
    let failed = move_media(&h.data, &media, &|_, _| {}, &|| false);
    LIST_FAILS.with_borrow_mut(|f| *f = None);
    assert!(listed.is_err(), "the listing says it couldn't read");
    assert!(matches!(failed, Err(MoveError::Failed(_))), "{failed:?}");
    assert_eq!(tree(&h.data), before);
    assert!(!media.exists() && tree(&h.card).is_empty(), "nothing on the card");

    let gone = h.storage.join("5E6F-7A8B").join(CARD_FOLDER);
    assert!(inventory(&gone).is_err(), "a card taken out holds no empty library");
    assert!(matches!(move_media(&gone, &h.data, &|_, _| {}, &|| false), Err(MoveError::Failed(_))));
    use_card(&h.data, &h.card);
    let away = h.eject();
    let stand_in = dir(&h.data);
    assert!(inventory(&stand_in).is_err());
    assert!(move_media(&stand_in, &h.data, &|_, _| {}, &|| false).is_err(), "the stand-in is inside the data folder: refused too");
    h.insert(&away);
    assert_eq!(size(&h.card.join(CARD_FOLDER)), Some(0), "a card's folder not made yet holds nothing");
    assert!(size(&h.data).is_some_and(|n| n > 0));
}

/// The consoles' logos go to the card and back, the player's own and the downloaded ones, and show at each place; with
/// the card out nothing shows, and nothing is written inside instead.
#[test]
fn the_consoles_logos_move_with_the_artwork_and_wait_for_their_card() {
    use crate::media::system_spine::{self as spine, Limits, Source};
    let h = Handheld::new("media-logos");
    let logo = |w: u32| {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, 10);
        enc.set_color(png::ColorType::GrayscaleAlpha);
        enc.set_depth(png::BitDepth::Eight);
        let px: Vec<u8> = (0..w * 10).flat_map(|i| [0, if i % 3 == 0 { 255 } else { 0 }]).collect();
        enc.write_header().unwrap().write_image_data(&px).unwrap();
        out
    };
    let shown = || ["gba", "msx2+", "snes"].map(|k| spine::load(&h.data, k, true, Limits::Main).map(|l| (l.source, l.pic.w)));
    put(&h.data.join("system-spines/gba.png"), &logo(40));
    spine::keep(&h.data, "gba", Source::Monochrome, "wor", &logo(50)).unwrap();
    spine::keep(&h.data, "msx2+", Source::Wheel, "jp", &logo(60)).unwrap();
    let all = [Some((Source::User, 40)), Some((Source::Wheel, 60)), None];
    assert_eq!(shown(), all);
    let before = tree(&h.data);

    let media = prepare_card(&h.card).unwrap();
    let moved = move_media(&h.data, &media, &|_, _| {}, &|| false).unwrap();
    assert_eq!(moved.files, ["system-spines/cache/gba.png", "system-spines/cache/msx2+.png", "system-spines/gba.png"].map(PathBuf::from));
    use_card(&h.data, &h.card);
    remove_moved(&h.data, &media, &moved);
    assert!(!h.data.join("system-spines").exists(), "nothing of them left inside");
    assert_eq!(shown(), all, "all on the card");

    let away = h.eject();
    assert_eq!(shown(), [None, None, None]);
    assert!(spine::keep(&h.data, "snes", Source::Monochrome, "wor", &logo(70)).is_err(), "no place to write to");
    assert!(!h.data.join("system-spines").exists());
    h.insert(&away);
    assert_eq!(shown(), all, "back with the card");

    let back = move_media(&media, &h.data, &|_, _| {}, &|| false).unwrap();
    use_internal(&h.data);
    remove_moved(&media, &h.data, &back);
    assert_eq!(tree(&h.data), before, "inside again, byte for byte");
    assert_eq!(shown(), all);
}

/// Two different logos of the player's under one name, one at each place: a move keeps both, there and back; the rest of
/// the artwork moves as ever, and what ScreenScraper sent is replaced by the one in use.
#[test]
fn a_move_never_overwrites_a_logo_of_the_players_own() {
    let h = Handheld::new("media-logo-conflict");
    let media = prepare_card(&h.card).unwrap();
    let [inside, outside] = [&h.data, &media].map(|d| d.join("system-spines/gba.png"));
    put(&inside, b"inside's own");
    put(&outside, b"the card's own");
    put(&h.data.join("system-spines/snes.png"), b"only inside");
    put(&h.data.join("system-spines/nes.png"), b"the same");
    put(&media.join("system-spines/nes.png"), b"the same");
    put(&h.data.join("system-spines/cache/gba.png"), b"in use");
    put(&media.join("system-spines/cache/gba.png"), b"older");
    let both = || (std::fs::read(&inside).unwrap(), std::fs::read(&outside).unwrap());
    let kept = (b"inside's own".to_vec(), b"the card's own".to_vec());

    let done = std::cell::Cell::new((0, 0));
    let moved = move_media(&h.data, &media, &|at, all| done.set((at, all)), &|| false).unwrap();
    assert_eq!(done.get().0, done.get().1, "the progress ends at its end");
    assert_eq!(moved.files, ["system-spines/cache/gba.png", "system-spines/nes.png", "system-spines/snes.png"].map(PathBuf::from));
    assert_eq!(both(), kept, "after the copies");
    use_card(&h.data, &h.card);
    remove_moved(&h.data, &media, &moved);
    assert_eq!(both(), kept, "after the switch");
    assert_eq!(std::fs::read(media.join("system-spines/snes.png")).unwrap(), b"only inside");
    assert_eq!(std::fs::read(media.join("system-spines/cache/gba.png")).unwrap(), b"in use");
    assert_eq!(tree(&h.data.join("system-spines")).len(), 1, "only the other original is still inside");

    let back = move_media(&media, &h.data, &|_, _| {}, &|| false).unwrap();
    use_internal(&h.data);
    remove_moved(&media, &h.data, &back);
    tidy_card(&media);
    assert_eq!(both(), kept, "and back");
    assert_eq!(std::fs::read(h.data.join("system-spines/snes.png")).unwrap(), b"only inside");

    // A move that fails takes neither away.
    put(&h.data.join("system-spines/zx.png"), b"last");
    fail_copy_after(0);
    let failed = move_media(&h.data, &media, &|_, _| {}, &|| false);
    fail_copy_after(usize::MAX);
    assert!(matches!(failed, Err(MoveError::Failed(_))), "{failed:?}");
    assert_eq!(both(), kept, "after a failed one");
}
