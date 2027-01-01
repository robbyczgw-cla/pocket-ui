use super::*;
use crate::testutil::TestDir;

fn put(dir: &Path, files: &[&str]) {
    for f in files {
        let path = dir.join(f);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, f.as_bytes()).unwrap();
    }
}

fn library(dir: &Path, kind: Kind) -> Library {
    Library::of(kind, vec![read(dir, kind, || false).unwrap()])
}

/// Shape, name and the titles of the parts of each card.
fn shown(l: &Library) -> Vec<(Shape, &str, Vec<&str>)> {
    l.titles.iter().map(|t| (t.shape, t.name.as_str(), t.parts.iter().map(|p| p.title.as_str()).collect())).collect()
}

#[test]
fn single_videos_are_films_and_folders_of_them_are_series() {
    let d = TestDir::new("media-films");
    put(
        &d,
        &[
            "Zoo trip.mp4", "The_Long.Way.Home.mkv", "readme.txt", "Holiday/holiday.mov",
            "Show/Season 10/E1.mkv", "Show/Season 2/E10.mkv", "Show/Season 2/E2.mkv", "Show/Making of.mkv",
            "Shelf/Other show/Staffel 1/a.avi", "Shelf/Other show/Staffel 1/b.avi",
            // What only looks like a season is a series of its own.
            "Seasons of the sea/1.mp4", "Seasons of the sea/2.mp4",
        ],
    );
    let l = library(&d, Kind::Video);
    assert_eq!(
        shown(&l),
        [
            (Shape::Film, "holiday", vec!["holiday"]),
            (Shape::Series, "Other show", vec!["a", "b"]),
            (Shape::Series, "Seasons of the sea", vec!["1", "2"]),
            (Shape::Series, "Show", vec!["Making of", "E2", "E10", "E1"]),
            (Shape::Film, "The Long Way Home", vec!["The Long Way Home"]),
            (Shape::Film, "Zoo trip", vec!["Zoo trip"]),
        ]
    );
    let seasons: Vec<_> = l.titles[3].parts.iter().map(|p| p.season.as_deref()).collect();
    assert_eq!(seasons, [None, Some("Season 2"), Some("Season 2"), Some("Season 10")]);
}

#[test]
fn folders_of_music_are_albums_and_a_disc_says_whose_it_is() {
    let d = TestDir::new("media-albums");
    put(&d, &["Band/Album/02 b.flac", "Band/Album/01 a.flac", "Band/Best of/CD2/1.mp3", "Band/Best of/cover.jpg", "loose.ogg", "film.mkv"]);
    let l = library(&d, Kind::Music);
    // Songs in no folder come last; the page has a name for them.
    assert_eq!(shown(&l), [(Shape::Album, "Album", vec!["01 a", "02 b"]), (Shape::Album, "Best of CD2", vec!["1"]), (Shape::Album, "", vec!["loose"])]);
    assert_eq!(l.titles[1].cover.as_deref(), Some("Band/Best of/cover.jpg"));
}

#[test]
fn the_players_own_pictures_and_subtitles_go_with_the_right_title() {
    let d = TestDir::new("media-covers");
    put(
        &d,
        &[
            "A.mkv", "a.JPG", "A.srt", "A.en.SRT", "A 2.mkv", "A 2.srt", "folder.jpg",
            "Own/x.mkv", "Own/folder.png", "Own/poster.jpg",
            "Show/1.mkv", "Show/2.mkv", "Show/1.jpg", "Show/show.jpg", "Show/cover.jpg",
        ],
    );
    let l = library(&d, Kind::Video);
    let covers: Vec<_> = l.titles.iter().map(|t| (t.name.as_str(), t.cover.as_deref())).collect();
    assert_eq!(covers, [("A", Some("a.JPG")), ("A 2", None), ("Show", Some("Show/show.jpg")), ("x", Some("Own/poster.jpg"))]);
    let subs: Vec<_> = l.titles[..2].iter().map(|t| t.parts[0].subs.iter().map(String::as_str).collect::<Vec<_>>()).collect();
    assert_eq!(subs, [vec!["A.en.SRT", "A.srt"], vec!["A 2.srt"]]);
}

#[test]
fn links_and_litter_are_passed_over_and_odd_names_are_told() {
    use std::os::unix::ffi::OsStrExt;
    let d = TestDir::new("media-odd");
    let outside = TestDir::new("media-odd-outside");
    put(&outside, &["secret.mkv"]);
    put(&d, &["ok.mkv", "._ok.mkv", ".hidden/x.mkv", "$RECYCLE.BIN/y.mkv"]);
    std::os::unix::fs::symlink(&outside, d.join("linked")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.mkv"), d.join("linked.mkv")).unwrap();
    std::fs::write(d.join(OsStr::from_bytes(b"caf\xe9.mkv")), b"x").unwrap();
    let l = library(&d, Kind::Video);
    assert_eq!(shown(&l), [(Shape::Film, "ok", vec!["ok"])]);
    assert_eq!((l.odd, l.odd_names.as_slice(), l.cut), (1, &["caf\u{fffd}.mkv".to_string()][..], false));

    // A part that became a link after the list was made is not opened either.
    std::fs::remove_file(d.join("ok.mkv")).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.mkv"), d.join("ok.mkv")).unwrap();
    assert!(l.open(Kind::Video, &l.titles[0], &l.titles[0].parts[0]).is_err());
}

#[test]
fn a_large_collection_ends_with_a_note_not_with_a_hang() {
    let deep = TestDir::new("media-deep");
    let level = |n: usize| (0..n).map(|i| format!("d{i}/")).collect::<String>();
    put(&deep, &[&format!("{}in.mkv", level(MAX_DEPTH)), &format!("{}out.mkv", level(MAX_DEPTH + 1))]);
    let l = library(&deep, Kind::Video);
    assert_eq!((shown(&l).len(), l.titles[0].name.as_str(), l.cut), (1, "in", true));

    let mut list = Listing::default();
    let taken = (0..MAX_FILES + 5).filter(|i| list.file(Kind::Music, &format!("Album {}/{i}.mp3", i / 12), 1)).count();
    assert!(taken == MAX_FILES && list.cut);
    let l = Library::of(Kind::Music, vec![list]);
    assert_eq!((l.titles.iter().map(|t| t.parts.len()).sum::<usize>(), l.cut), (MAX_FILES, true));

    // The player went back: nothing more is read.
    assert_eq!(read(&deep, Kind::Video, || true).unwrap_err().kind(), io::ErrorKind::Interrupted);
}

#[test]
fn the_folder_is_found_in_any_spelling_made_once_and_never_guessed_between_two() {
    let d = TestDir::new("media-folder");
    assert_eq!(folder(&d, Kind::Video, None).unwrap(), Folder::Missing);
    assert_eq!(folder_or_make(&d, Kind::Video, None).unwrap(), Folder::Here(d.join("Videos")));
    std::fs::create_dir(d.join("music")).unwrap();
    assert_eq!(folder_or_make(&d, Kind::Music, None).unwrap(), Folder::Here(d.join("music")));
    assert!(!d.join("Music").exists());

    std::fs::create_dir(d.join("videos")).unwrap();
    assert_eq!(folder_or_make(&d, Kind::Video, None).unwrap(), Folder::Two(vec!["Videos".into(), "videos".into()]));
    assert_eq!(folder(&d, Kind::Video, Some("videos")).unwrap(), Folder::Here(d.join("videos")));
    // The chosen one is gone: the other one is the only one.
    std::fs::remove_dir(d.join("videos")).unwrap();
    assert_eq!(folder(&d, Kind::Video, Some("videos")).unwrap(), Folder::Here(d.join("Videos")));
    // No card, no folder: an error, not an empty library.
    assert!(folder_or_make(&d.join("gone"), Kind::Video, None).is_err());
}

#[test]
fn a_saved_place_shows_only_where_it_can_mean_one_thing() {
    let d = TestDir::new("media-places");
    put(&d, &["Show/1.mkv", "Show/2.mkv"]);
    let l = library(&d, Kind::Video);
    let (title, first) = (&l.titles[0], &l.titles[0].parts[0]);
    let (_, media) = l.open(Kind::Video, title, first).unwrap();
    let item = Item { media, pos_ms: 1000, dur_ms: 9000, done: false, s: 1, n: 1, at: 0, audio: String::new(), sub: String::new() };
    let mut view = View { items: vec![item.clone()], ..View::default() };
    assert_eq!(l.place(&view, title, first).map(|i| i.pos_ms), Some(1000));
    assert_eq!(l.place(&view, title, &title.parts[1]), None);
    // Another file of the same name and size was there before: which one this is shows only when it is opened.
    view.items.push(Item { media: Media { mark: "other".into(), ..item.media.clone() }, ..item });
    assert_eq!(l.place(&view, title, first), None);
}
