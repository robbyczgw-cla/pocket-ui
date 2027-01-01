//! Part of the pocket-ui binary: Android's "Read your games" (the Handheld view, android/handheld), a sheet of pocket-ui's
//! own instead of Android's AlertDialog (docs/user/android-index.md.inc "Your games"). The view reads the games where they are
//! (ROMs/<system>), which Android allows only with All files access (the storage permission before Android 11).
//!
//! While Android doesn't allow it and no folder was picked, the sheet stands over whatever page is up (the first start's,
//! the shelf): what the access is for, what pocket-ui does with it, and the other way. A opens Android's page for the access
//! (that page is Android's own and can't be ours), X Android's folder picker: a picked folder is read through Android
//! without the access (`android_handheld::picked`). Each time the view comes back in front, and again once background
//! picked-folder sync finishes (`UserEvent::FoldersRead`), it looks again (`android_files_check`): access given or a
//! folder picked, the sheet is gone and the folders are read. B puts it off for this run (a player without games yet, a TV
//! without a folder picker): "Your games" and Add games keep both ways. Every other button but volume, power and HOME waits
//! behind it. On a touch screen the hint pills are the ways (a tap is that button's press); nothing else of the page can be
//! touched. The first start's welcome comes before it: while that page is up the sheet neither shows nor takes a button.

use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::text::Face;
use pocket_ui::type_scale;

use std::sync::Mutex;

use super::{App, CANCEL, CONFIRM, NU_PAD};

thread_local! {
    /// The sheet waits behind the welcome (`App::android_files_wait`), so the page keeps its buttons (`takes`). The UI's thread
    /// alone paints and presses.
    static WAITS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(crate) const TITLE: &str = "Read your games";
/// What it is for, what pocket-ui does there, and the way without it (three paragraphs, each a line of the tables).
pub(crate) const WHAT: &str = "Direct file access loads games faster and unlocks full box art, spines and saves. pocket-ui only reads your games and pictures there.";
/// The Handheld view itself keeps no copy outside the app (no copy of the saves into a games
/// folder): the sheet points at Save backup instead of promising a copy after every game.
pub(crate) const SAVES: &str = "Your saves live in the app's own folder. Settings › System › Save backup puts them into one file you can keep.";
pub(crate) const WITHOUT: &str = "Press A to allow all files access first (recommended). Prefer one folder only? Press X to pick it.";
pub(crate) const ALLOW: &str = "Allow access";
pub(crate) const PICK: &str = "Pick a folder";
pub(crate) const LATER: &str = "Later";

/// Why the view got no games: from Android's folder picker, a folder picked with it, or the answer to the storage question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trouble {
    NoPicker,
    Cancelled,
    Refused,
    Big,
    /// The storage question before Android 11 was answered with no.
    Denied,
}

impl Trouble {
    const ALL: [Trouble; 5] = [Trouble::NoPicker, Trouble::Cancelled, Trouble::Refused, Trouble::Big, Trouble::Denied];

    /// The words of `PocketBase.folderTrouble` and `listingTrouble`.
    fn of(word: &str) -> Option<Trouble> {
        match word {
            "no-picker" => Some(Trouble::NoPicker),
            "cancelled" => Some(Trouble::Cancelled),
            "refused" => Some(Trouble::Refused),
            "big" => Some(Trouble::Big),
            "denied" => Some(Trouble::Denied),
            _ => None,
        }
    }

    pub(crate) fn line(self) -> &'static str {
        match self {
            Trouble::NoPicker => "This device has no folder picker. Allow all files access instead, then pocket-ui finds your ROMs folder by itself.",
            Trouble::Cancelled => "No folder was picked. Nothing changed.",
            Trouble::Refused => "pocket-ui can't read this folder. Pick one on this device's storage or its SD card.",
            Trouble::Big => "This folder has more than 50,000 files and folders. Pick a smaller one, such as your ROMs folder.",
            Trouble::Denied => "Storage access denied. A asks again. If app settings open instead, turn on Storage under Permissions.",
        }
    }
}

/// What the threads that ask Android left for `App::android_files_check`: the trouble, and whether it was found as the app
/// started (then only the sheet says it, no notice at every start).
static TROUBLE: Mutex<Option<(Trouble, bool)>> = Mutex::new(None);
/// The folders whose trouble was told since a folder was last asked for: each return to the front reads them all again.
static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn locked<T>(m: &'static Mutex<T>) -> std::sync::MutexGuard<'static, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Android's folder picker is opened: what was told before may be told again.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn folder_asked() {
    locked(&TOLD).clear();
}

/// The picker's own word (`PocketBase.folderTrouble`). True when there is something to say.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn picker_said(word: &str) -> bool {
    let trouble = Trouble::of(word);
    if let Some(t) = trouble {
        *locked(&TROUBLE) = Some((t, false));
    }
    trouble.is_some()
}

/// The picked folder `tree` was not read now, `word` says why. `listed`: its last listing is still on the shelf; then only a
/// folder grown too big is news (a card that is out comes back).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn folder_unread(tree: &str, listed: bool, word: &str, at_start: bool) {
    let trouble = if Trouble::of(word) == Some(Trouble::Big) { Trouble::Big } else { Trouble::Refused };
    if listed && trouble != Trouble::Big {
        return;
    }
    let mut told = locked(&TOLD);
    if !told.iter().any(|t| t == tree) {
        told.push(tree.to_string());
        *locked(&TROUBLE) = Some((trouble, at_start));
    }
}

fn take_trouble() -> Option<(Trouble, bool)> {
    // Under the headless test driver Android's word comes from a file in its folder.
    if let Some(dir) = super::test_driver_dir() {
        let file = dir.join("folder-trouble");
        if let Ok(word) = std::fs::read_to_string(&file) {
            let _ = std::fs::remove_file(&file);
            picker_said(word.trim());
        }
    }
    locked(&TROUBLE).take()
}

/// Folders picked with Android's folder picker (`android_handheld::picked`), all and those read through Android.
fn picked(data_dir: &std::path::Path) -> (usize, usize) {
    pocket_ui::android_handheld::picked::count(data_dir)
}

/// Whether Android lets the view read the files in the games folders now (one quick call into Java).
fn readable() -> bool {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    {
        pocket_ui::platform::android::string("filesAccess") == "true"
    }
    #[cfg(not(all(target_os = "android", feature = "handheld")))]
    {
        // Under the headless test driver only: `POCKETUI_ANDROID_FILES_DENIED=1` exercises the denied-access
        // path end-to-end without JNI.
        !(super::test_driver_dir().is_some() && std::env::var_os("POCKETUI_ANDROID_FILES_DENIED").is_some_and(|v| v == "1"))
    }
}

/// Whether Android currently lets the view read games directly from shared storage.
pub(crate) fn has_files_access() -> bool {
    readable()
}

/// Opens Android's All files access permission page (or storage permission before API 30).
pub(crate) fn ask_files_access() {
    #[cfg(all(target_os = "android", feature = "handheld"))]
    if let Err(e) = pocket_ui::platform::android::strings("askFilesAccess", &[]) {
        eprintln!("files access: askFilesAccess: {e}");
    }
}

/// Whether the "Read your games" sheet must stand over the view: on Android (outside a snapshot), while All files
/// access is denied and no picked folder is read through Android (`picked.json`).
pub(crate) fn should_ask(android_profile: bool, snapshot: bool, readable: bool, data_dir: &std::path::Path) -> bool {
    android_profile && !snapshot && !readable && picked(data_dir).1 == 0
}

/// The buttons the sheet keeps from the page behind it: everything a page would act on. Volume, power and HOME (the
/// quick settings) keep their own ways.
pub(crate) fn takes(b: Button) -> bool {
    !WAITS.get() && !matches!(b, Button::VolUp | Button::VolDown | Button::Power | Button::Mode)
}

impl App {
    /// At start, on resume, and after background picked-folder sync (`UserEvent::FoldersRead`): the sheet is up
    /// exactly while Android doesn't allow the access and no folder was picked to read through Android instead.
    pub(crate) fn android_files_check(&mut self) {
        let has_access = readable();
        if let Some(s) = self.setup.as_mut() {
            s.set_android_files_access(has_access);
        }
        let ask = !self.starter.files_later && should_ask(pocket_ui::device::android_profile(), super::snapshot_run(), has_access, &self.data_dir);
        self.android_files_wait();
        self.android_folder_trouble(ask);
        if ask != self.android_files_ask {
            println!("files access: {}", if ask { "not allowed, asking" } else { "allowed" });
            self.android_files_ask = ask;
            self.request_redraw();
        }
        // Each time the access is there after it wasn't (at the start too), not only when the sheet goes: the sheet also goes
        // for a picked folder, and the access may come much later, in Android's settings.
        if has_access && !std::mem::replace(&mut self.android_files_access, has_access) {
            self.android_save_mirror_check_first_access();
        }
        self.android_files_access = has_access;
    }

    /// Why the folder picker gave no games: on the sheet while that is up (a notice would wait unseen behind it), else over the
    /// page: a picker the player closed is a short word, the rest stays until it is read.
    fn android_folder_trouble(&mut self, sheet: bool) {
        if !sheet {
            self.starter.folder_trouble = None;
        }
        match take_trouble() {
            Some((t, _)) if sheet => {
                self.starter.folder_trouble = Some(t.line());
                self.request_redraw();
            }
            Some((Trouble::Cancelled, _)) => {
                self.toast = Some((pocket_ui::i18n::tr(Trouble::Cancelled.line()), std::time::Instant::now()));
                self.toast_over_page = true;
                self.request_redraw();
            }
            Some((t, false)) => self.warn(t.line()),
            _ => {}
        }
    }

    /// The language comes first: whether the welcome is up, with the sheet behind it.
    fn android_files_wait(&mut self) -> bool {
        let waits = self.setup.as_ref().is_some_and(|s| s.at() == "welcome");
        WAITS.set(waits);
        waits
    }

    /// A: Android's page for the access; X: Android's folder picker; B: not now. Every other button the sheet takes waits.
    pub(crate) fn android_files_press(&mut self, b: Button) {
        if b == CONFIRM {
            self.play_sound(pocket_ui::ui_sound::Sound::Confirm);
            ask_files_access();
        } else if b == Button::North {
            self.play_sound(pocket_ui::ui_sound::Sound::Confirm);
            self.starter.folder_trouble = None;
            self.request_redraw();
            #[cfg(all(target_os = "android", feature = "handheld"))]
            {
                if let Err(e) = pocket_ui::platform::android::strings("chooseFolderAt", &[""]) {
                    eprintln!("files access: chooseFolderAt: {e}");
                }
                super::app_android::watch_picker();
            }
        } else if b == CANCEL {
            self.play_sound(pocket_ui::ui_sound::Sound::Back);
            self.starter.files_later = true;
            self.android_files_check();
        }
    }

    /// The sheet over the page, and its hints (as the Battery page's "Reset the battery reading?").
    pub(crate) fn paint_android_files(&mut self, c: &mut Canvas) {
        if self.android_files_wait() {
            return;
        }
        // Only the sheet can be touched: the page's targets go, its ways are the hint pills (a tap is that button's
        // press, `tap_button`), so a device without a pad gets out too.
        self.hits.clear();
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        pocket_ui::text::boxes::covered();
        let w = type_scale::wide(900, 30).min(c.w - 2 * NU_PAD - 96);
        let small = 30u32;
        let step = type_scale::line(small, 10);
        // What went wrong comes first; what the access is for was read before the picker was opened and gives it the room.
        let first = self.starter.folder_trouble.unwrap_or(WHAT);
        let paragraphs: Vec<Vec<String>> = [first, SAVES, WITHOUT].into_iter().map(|p| self.text.wrap_prose(Face::Body, small, p, w)).collect();
        let title_h = type_scale::px(50) as i32;
        let body_h: i32 = paragraphs.iter().map(|p| p.len() as i32 * step).sum::<i32>() + (paragraphs.len() as i32 - 1) * 16;
        let h = title_h + 36 + body_h;
        let top = pocket_ui::kit::header_bottom(c.h);
        let bottom = pocket_ui::kit::hint_bar_top(c.h) - 24;
        let (x, y) = ((c.w - w) / 2, (top + (bottom - top - h) / 2).max(top + 48));
        pocket_ui::kit::sheet(c, x - 48, y - 48, w + 96, h + 96);
        let head = self.text.fit(Face::Title, 50, TITLE, w);
        self.text.draw(c, Face::Title, 50, x, y + title_h, pal().chalk, &head);
        let mut by = y + title_h + 36;
        for (i, lines) in paragraphs.iter().enumerate() {
            for l in lines {
                by += step;
                self.text.draw(c, Face::Body, small, x, by - 10, if i == 0 { pal().text } else { pal().quiet }, l);
            }
            by += 16;
        }
        // The page's own hints go, as under a dialog (`app_rescue::paint_dialog`): only the sheet's are left to read and tap.
        c.rect(0, pocket_ui::kit::hint_bar_top(c.h) - 12, c.w, c.h - pocket_ui::kit::hint_bar_top(c.h) + 12, pal().void);
        self.nu_hints(c, &[("A", ALLOW), ("X", PICK), ("B", LATER)]);
    }

    /// `--snapshot android-files` (any page with `:files-ask`): the sheet as Android shows it without the access, with
    /// `:trouble=<word>` after a folder picker that gave no games (`Trouble::of`).
    pub(crate) fn android_files_snapshot(&mut self, state: &str) {
        if state.split(':').next() == Some("android-files") || state.split(':').any(|p| p == "files-ask") {
            self.android_files_ask = true;
            self.starter.folder_trouble = state.split(':').find_map(|p| Trouble::of(p.strip_prefix("trouble=")?)).map(Trouble::line);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sheet tells the truth about saves, in every language: where they are and the way to a copy (Save backup). It
    /// promised a copy into the Mobile view's "pocket-ui saves" when a game ends, which only the Mobile view makes.
    /// Android's dialog is gone from the Handheld view, its A asks Android through `askFilesAccess`.
    #[test]
    fn read_your_games_is_our_sheet_and_tells_the_truth_about_saves() {
        for lang in pocket_ui::i18n::Lang::ALL {
            let saves = pocket_ui::i18n::tr_in(lang, SAVES);
            assert!(saves.contains(&pocket_ui::i18n::tr_in(lang, "Save backup")), "{lang:?} names Save backup: {saves}");
            assert!(!saves.contains("pocket-ui saves"), "{lang:?} promises no copy the view never makes: {saves}");
            for lie in ["saves stay in the app's own folder", "Spielstände bleiben im App-Ordner", "quedan en la carpeta de la app"] {
                assert!(!saves.contains(lie), "{lang:?}: {lie}");
            }
        }
        let java = include_str!("../android/java/xyz/pocketui/app/HandheldActivity.java");
        assert!(!java.contains("AlertDialog"), "no Android dialog in the Handheld view");
        assert!(java.contains("public String askFilesAccess()"), "A on the sheet asks Android");
        assert!(java.contains("ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION"));
    }

    /// 0.9.1: the Mobile view is gone; the sheet's other way is Android's folder picker, in every language, and nothing on it
    /// sends the player to a view that isn't there.
    #[test]
    fn the_sheets_other_way_is_the_folder_picker_not_the_gone_mobile_view() {
        for lang in pocket_ui::i18n::Lang::ALL {
            for line in [WITHOUT, PICK] {
                let t = pocket_ui::i18n::tr_in(lang, line);
                assert!(lang != pocket_ui::i18n::Lang::De || t != line, "German has {line}");
                for gone in ["Mobile", "Mobil"] {
                    assert!(!t.contains(gone), "{lang:?}: {t}");
                }
            }
        }
        let src = include_str!("app_android_files.rs");
        assert!(!src.contains(&["setView", "\"mobile\""].concat()), "no way into the Mobile view");
        assert!(src.contains("strings(\"chooseFolderAt\""), "X opens Android's folder picker");
    }

    #[test]
    fn the_sheet_keeps_the_pages_buttons_and_leaves_volume_power_and_home() {
        for b in [Button::East, Button::South, Button::North, Button::West, Button::Up, Button::Down, Button::Start, Button::Select, Button::L1, Button::R1] {
            assert!(takes(b), "{b:?} waits behind the sheet");
        }
        for b in [Button::VolUp, Button::VolDown, Button::Power, Button::Mode] {
            assert!(!takes(b), "{b:?} keeps its own way");
        }
    }

    /// What Android left about a picked folder is told once until a folder is asked for again: every return to the front reads
    /// the folders anew. A folder still on the shelf from its last listing (its card is out) says nothing, unless it grew
    /// too big. What was found as the app started stays off the shelf (`App::android_folder_trouble`).
    #[test]
    fn a_folder_without_games_is_told_once_until_the_next_pick() {
        folder_asked();
        assert!(!picker_said("") && !picker_said("later"), "nothing to say");
        assert_eq!(take_trouble(), None);
        for t in Trouble::ALL {
            let word = ["no-picker", "cancelled", "refused", "big", "denied"].into_iter().find(|w| Trouble::of(w) == Some(t)).expect("Android has a word for it");
            assert!(picker_said(word));
            assert_eq!((take_trouble(), take_trouble()), (Some((t, false)), None), "{word}");
            for lang in pocket_ui::i18n::Lang::ALL {
                let said = pocket_ui::i18n::tr_in(lang, t.line());
                assert!(lang == pocket_ui::i18n::Lang::En || said != t.line(), "{lang:?} has {word}");
            }
        }
        folder_unread("a", true, "", false);
        assert_eq!(take_trouble(), None, "its games are still here");
        folder_unread("a", false, "", false);
        assert_eq!(take_trouble(), Some((Trouble::Refused, false)));
        folder_unread("a", false, "", false);
        assert_eq!(take_trouble(), None, "told already");
        folder_unread("b", true, "big", false);
        assert_eq!(take_trouble(), Some((Trouble::Big, false)));
        folder_asked();
        folder_unread("b", false, "big", true);
        assert_eq!(take_trouble(), Some((Trouble::Big, true)), "asked again: told again");
        folder_asked();
    }

    #[test]
    fn should_ask_follows_access_and_picked_document_folders() {
        use pocket_ui::android_handheld::picked;
        use pocket_ui::document_library::Document;

        let dir = tempfile::Builder::new().prefix("android-files-ask-").tempdir().unwrap();
        let data = dir.path();
        let tree = "content://com.android.externalstorage.documents/tree/primary%3AROMs";

        assert!(!should_ask(false, false, false, data), "non-Android never shows the sheet");
        assert!(!should_ask(true, true, false, data), "snapshot runs never auto-show the sheet");
        assert!(!should_ask(true, false, true, data), "All files access hides the sheet without picked folders");
        assert!(should_ask(true, false, false, data), "denied access with no picked.json shows the sheet");

        // A path-only folder cannot be read without All files access: the sheet stays up.
        let mut index = picked::Index::default();
        picked::keep_by_path(data, &mut index, tree);
        index.save(data).unwrap();
        assert!(should_ask(true, false, false, data), "path-only entry does not satisfy denied access");

        // Once SAF sync saves a document-backed folder into picked.json, the sheet dismisses.
        let doc = Document {
            uri: "content://com.android.externalstorage.documents/tree/primary%3AROMs/document/primary%3AROMs%2Fgba%2Ftest.gba".into(),
            id: "primary:ROMs/gba/test.gba".into(),
            authority: "com.android.externalstorage.documents".into(),
            relative: "gba/test.gba".into(),
            root_name: "ROMs".into(),
            size: 1024,
            sheet: String::new(),
        };
        picked::sync(data, &mut index, tree, &[doc]).unwrap();
        index.save(data).unwrap();
        assert!(!should_ask(true, false, false, data), "SAF document folder dismisses the sheet");

        // Removing all picked folders while All files access is still denied brings the sheet back.
        assert!(picked::forget_others(data, &mut index, &[]));
        index.save(data).unwrap();
        assert!(should_ask(true, false, false, data), "losing the last SAF folder shows the sheet again");
    }

    #[test]
    fn read_your_games_explains_direct_access_before_folder_picker_in_every_language() {
        assert!(!WHAT.contains('—') && !WHAT.contains('–') && !WITHOUT.contains('—') && !WITHOUT.contains('–'));
        assert!(WHAT.contains("faster") && WHAT.contains("box art") && WHAT.contains("spines") && WHAT.contains("saves"));
        assert!(WITHOUT.contains("Press A") && WITHOUT.contains("Press X"));
        for lang in pocket_ui::i18n::Lang::ALL {
            for line in [WHAT, WITHOUT, ALLOW, PICK, LATER] {
                let tr = pocket_ui::i18n::tr_in(lang, line);
                assert!(!tr.contains('—') && !tr.contains('–'), "{lang:?} uses dash in {tr}");
                if lang != pocket_ui::i18n::Lang::En {
                    assert_ne!(tr, line, "{lang:?} is missing translation for {line}");
                }
            }
        }
    }
}
