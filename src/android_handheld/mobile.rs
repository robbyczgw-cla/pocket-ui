//! What the Mobile view kept, carried into the handheld view (0.9.1: the Mobile view is gone, the handheld view is pocket-ui
//! for Android). A player who used it lands in the handheld view with their games, set up as they had it:
//!
//! - **Their games folders** are Android's list of picked folders, which the handheld view reads (`picked`): nothing to
//!   carry, and its games keep the keys their saves and moments are under (`game_key`).
//! - **Their choices** (language, look, text size, colours, letters, button symbols, motion, Cozy extras, light or dark,
//!   cozy or quick) go into `settings.json` when the handheld view wasn't set up yet; its first start is then done.
//! - **Favourites and case stickers** (launcher.json, by document) go onto the same games here (`favorites.json`,
//!   `library.json`), once each; one whose game isn't on the shelf yet (a folder Android lists later) waits for a later start.
//! - **Play history** comes every start (`take_mobile_history`); **Plays with, the Android games, the Game Boy core and the
//!   download channel** stay in launcher.json, which the handheld view reads for them; **achievements** were one folder
//!   already (`share_account`).
//!
//! What was carried is noted in `mobile-carried.json` in the view's data folder; launcher.json itself stays as it was.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The note of what was carried, in the view's data folder.
pub const NOTE: &str = "mobile-carried.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct Note {
    #[serde(default)]
    settings: bool,
    #[serde(default)]
    favourites: BTreeSet<String>,
    #[serde(default)]
    stickers: BTreeSet<String>,
}

/// What one start carried.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Carried {
    pub settings: bool,
    pub favourites: usize,
    pub stickers: usize,
}

/// The choices that have the same names and shapes in both views' files, as they are copied.
const SAME: [&str; 14] = ["language", "text_size", "colours", "font", "retro_colours", "prompts", "motion", "extras", "gba_model", "theme", "boot_screen", "mono_audio", "headphone_pause_off", "game_buttons"];

/// Carries what the Mobile view kept (`files`: the app's folder with launcher.json) into the handheld view (`view_data`), as
/// far as it isn't carried yet. `es_systems`: the view's system list, to place each game. Nothing to carry without a
/// launcher.json of a Mobile view that was used.
pub fn carry(view_data: &Path, files: &Path, es_systems: &str) -> Carried {
    let mut done = Carried::default();
    let Some(launcher) = crate::fsutil::read_json_or_backup::<serde_json::Value>(&files.join("launcher.json")).filter(serde_json::Value::is_object) else { return done };
    let note_path = view_data.join(NOTE);
    let mut note: Note = crate::fsutil::read_json_or_backup(&note_path).unwrap_or_default();
    let before = (note.settings, note.favourites.len(), note.stickers.len());
    if !note.settings {
        // Noted only once it is written (or there was nothing to write): a failed write is tried again next start.
        if let Ok(carried) = carry_settings(view_data, &launcher) {
            done.settings = carried;
            note.settings = true;
        }
    }
    let picked = super::picked::Index::load(view_data);
    let systems = super::system_dirs(es_systems);
    let place = |key: &str| -> Option<(String, String, PathBuf)> {
        let path = game_of(view_data, &picked, key)?;
        let (system, _) = systems.iter().filter(|(_, dir)| path.starts_with(dir)).max_by_key(|(_, dir)| dir.as_os_str().len())?;
        let name = crate::library::display_name(path.file_stem().and_then(|s| s.to_str()).unwrap_or_default());
        path.is_file().then(|| (system.clone(), name, path))
    };
    let favourites: Vec<&str> = launcher["favorites"].as_array().into_iter().flatten().filter_map(|k| k.as_str()).filter(|k| !note.favourites.contains(*k)).collect();
    if !favourites.is_empty() {
        let mut list = crate::favorites::Favorites::load(view_data);
        let mut placed = Vec::new();
        for key in favourites {
            let Some((system, name, path)) = place(key) else { continue };
            // A star the handheld view gave already stays (toggling it would take it off).
            if !list.contains(&path) {
                if let Err(e) = list.toggle(&system, &name, &path) {
                    eprintln!("mobile view: favourite not carried: {e}");
                }
            }
            placed.push((key, path));
        }
        // Noted only what the file holds now (a refused star is none; it is tried again next start).
        let saved = crate::favorites::Favorites::load(view_data);
        for (key, path) in placed.into_iter().filter(|(_, p)| saved.contains(p)) {
            let _ = path;
            note.favourites.insert(key.to_string());
            done.favourites += 1;
        }
    }
    let stickers: Vec<(&String, crate::case_stickers::CaseStickers)> = launcher["stickers"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !note.stickers.contains(*k))
        .filter_map(|(k, v)| Some((k, serde_json::from_value::<crate::case_stickers::CaseStickers>(v.clone()).ok()?)))
        .collect();
    if !stickers.is_empty() {
        let mut meta = crate::library_meta::LibraryMeta::load(view_data);
        for (key, case) in stickers {
            let Some((_, _, path)) = place(key) else { continue };
            // What the handheld view put on the case itself stays.
            if meta.case(&path).is_empty() && !case.is_empty() {
                if let Err(e) = meta.set_case_stickers(&path, case) {
                    eprintln!("mobile view: case stickers not carried: {e}");
                    continue;
                }
            }
            note.stickers.insert(key.clone());
            done.stickers += 1;
        }
    }
    if before != (note.settings, note.favourites.len(), note.stickers.len()) {
        if let Err(e) = crate::fsutil::write_json(&note_path, &note) {
            eprintln!("mobile view: {NOTE}: {e}");
        }
    }
    done
}

/// Where the handheld view has the game of a Mobile view's key: a document of the device's storage (its placeholder when its
/// folder is read through Android, else the file), or an Android game (`android_games`, its file in the view's folder).
fn game_of(view_data: &Path, picked: &super::picked::Index, key: &str) -> Option<PathBuf> {
    if let Some(package) = key.strip_prefix(crate::android_games::KEY_PREFIX) {
        let safe = !package.is_empty() && !package.contains('/') && !package.starts_with('.');
        return safe.then(|| view_data.join(crate::android_games::FOLDER).join(format!("{package}.{}", crate::android_games::EXTENSION)));
    }
    let id = key.strip_prefix(super::STORAGE_AUTHORITY)?.strip_prefix(':')?;
    super::picked::path_of_document(view_data, picked, id)
}

/// The Mobile view's choices into the handheld view's `settings.json`, when the handheld view wasn't set up yet and the
/// Mobile view was: its first start is done then. A choice this version can't read is left out, never the whole file.
fn carry_settings(view_data: &Path, launcher: &serde_json::Value) -> Result<bool, ()> {
    if launcher["onboarding_done"].as_bool() != Some(true) {
        return Ok(false);
    }
    let path = view_data.join(crate::settings::FILE);
    let mut base: serde_json::Value = crate::fsutil::read_json_or_backup(&path).filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}));
    if base["onboarded"].as_bool() == Some(true) {
        return Ok(false);
    }
    let mut taken: Vec<(&str, serde_json::Value)> = SAME.iter().filter_map(|k| Some((*k, launcher.get(*k).filter(|v| !v.is_null())?.clone()))).collect();
    // An older Mobile view wrote German as a switch.
    if launcher.get("language").is_none_or(serde_json::Value::is_null) {
        if let Some(german) = launcher["german"].as_bool() {
            taken.push(("language", if german { "de" } else { "en" }.into()));
        }
    }
    if let Some(light) = launcher["light"].as_bool() {
        taken.push(("appearance", if light { "light" } else { "dark" }.into()));
    }
    if let Some(cozy) = launcher["cozy"].as_bool() {
        taken.push(("animations", if cozy { "cozy" } else { "quick" }.into()));
    }
    let reads = |v: &serde_json::Value| serde_json::from_value::<crate::settings::Settings>(v.clone()).is_ok();
    for (key, value) in taken {
        let mut next = base.clone();
        next[key] = value;
        if reads(&next) {
            base = next;
        } else {
            eprintln!("mobile view: its {key} isn't one this version reads, left out");
        }
    }
    base["onboarded"] = true.into();
    crate::fsutil::write_json(&path, &base).map(|()| true).map_err(|e| eprintln!("mobile view: choices not carried, tried again next start: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// A Mobile view as a player left it in 0.8/0.9: German, light, the Retro letters, Large text, two favourites (one on
    /// internal storage, one an Android game), a sticker, history, Plays with and a folder of their own.
    fn mobile_launcher() -> serde_json::Value {
        serde_json::json!({
            "light": true, "language": "de", "text_size": "large", "font": "retro", "cozy": false,
            "onboarding_done": true, "theme": "cabinet",
            "favorites": ["com.android.externalstorage.documents:primary:ROMs/gba/Golden Sun.gba", "android-app:com.example.game", "com.android.externalstorage.documents:primary:ROMs/gba/Gone.gba"],
            "stickers": {"com.android.externalstorage.documents:primary:ROMs/gba/Golden Sun.gba": {"completed": true}},
            "played": {"com.android.externalstorage.documents:primary:ROMs/gba/Golden Sun.gba": 1764000000},
            "play_secs": {"com.android.externalstorage.documents:primary:ROMs/gba/Golden Sun.gba": 3600},
            "plays_with": {"psp": "org.ppsspp.ppsspp"},
            "android_games": {"com.example.game": "Example"},
            "gameboy_gambatte": true,
        })
    }

    fn es(dirs: &[(&str, &Path)]) -> String {
        dirs.iter().map(|(n, p)| format!("<system><name>{n}</name><path>{}</path></system>", p.display())).collect()
    }

    /// The player lands in the handheld view set up as they had the Mobile view, with its favourites and stickers on the
    /// same games, in a folder read through Android (placeholders); a second start carries nothing twice.
    #[test]
    fn a_mobile_views_choices_favourites_and_stickers_come_over_once() {
        let files = TestDir::new("mobile-carry");
        let view = files.join("handheld");
        std::fs::create_dir_all(&view).unwrap();
        crate::fsutil::write_json(&files.join("launcher.json"), &mobile_launcher()).unwrap();
        // Their folder, read through Android: the Golden Sun placeholder stands under picked/.
        let tree = "content://com.android.externalstorage.documents/tree/primary%3AROMs";
        let mut index = super::super::picked::Index::default();
        let doc = |name: &str| crate::document_library::Document { uri: format!("content://x/{name}"), id: format!("primary:ROMs/gba/{name}"), authority: super::super::STORAGE_AUTHORITY.into(), relative: format!("gba/{name}"), root_name: "ROMs".into(), sheet: String::new(), size: 1 };
        super::super::picked::sync(&view, &mut index, tree, &[doc("Golden Sun.gba")]).unwrap();
        index.save(&view).unwrap();
        let gba = super::super::picked::mirror_root(&view, "primary:ROMs").join("gba");
        let apps = view.join(crate::android_games::FOLDER);
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::write(apps.join("com.example.game.app"), "com.example.game").unwrap();
        let systems = es(&[("gba", &gba), ("android", &apps)]);

        let carried = carry(&view, &files, &systems);
        assert_eq!(carried, Carried { settings: true, favourites: 2, stickers: 1 }, "the gone game waits, nothing breaks");
        let s = crate::settings::Settings::load(&view);
        assert!(s.onboarded, "no second first start");
        assert_eq!(s.language, Some(crate::i18n::Lang::De));
        assert_eq!(s.appearance, crate::settings::Appearance::Light);
        assert_eq!(s.text_size, crate::text_size::TextSize::Large);
        assert_eq!(s.animations, Some(crate::settings::Animations::Quick));
        let favs = crate::favorites::Favorites::load(&view);
        assert!(favs.contains(&gba.join("Golden Sun.gba")), "{:?}", favs.list);
        assert!(favs.contains(&apps.join("com.example.game.app")));
        assert!(crate::library_meta::LibraryMeta::load(&view).case(&gba.join("Golden Sun.gba")).completed);
        assert_eq!(carry(&view, &files, &systems), Carried::default(), "carried once");
        // The game that was missing comes back (Android lists it later): its star comes then.
        super::super::picked::sync(&view, &mut index, tree, &[doc("Golden Sun.gba"), doc("Gone.gba")]).unwrap();
        index.save(&view).unwrap();
        assert_eq!(carry(&view, &files, &systems).favourites, 1);
    }

    /// A handheld view set up before keeps its own choices; a Mobile value this version can't read costs only that value.
    #[test]
    fn a_set_up_handheld_view_keeps_its_choices_and_a_bad_value_costs_only_itself() {
        let files = TestDir::new("mobile-carry-kept");
        let view = files.join("handheld");
        std::fs::create_dir_all(&view).unwrap();
        crate::fsutil::write_json(&files.join("launcher.json"), &mobile_launcher()).unwrap();
        std::fs::write(view.join(crate::settings::FILE), r#"{"onboarded":true,"language":"fr"}"#).unwrap();
        assert!(!carry(&view, &files, "").settings);
        assert_eq!(crate::settings::Settings::load(&view).language, Some(crate::i18n::Lang::Fr));

        let other = TestDir::new("mobile-carry-bad");
        let view = other.join("handheld");
        std::fs::create_dir_all(&view).unwrap();
        crate::fsutil::write_json(&other.join("launcher.json"), &serde_json::json!({"onboarding_done": true, "german": true, "text_size": "gigantic", "font": 7})).unwrap();
        assert!(carry(&view, &other, "").settings);
        let s = crate::settings::Settings::load(&view);
        assert!(s.onboarded);
        assert_eq!(s.language, Some(crate::i18n::Lang::De), "an older Mobile view's German switch");
    }

    /// No Mobile view used (no launcher.json, or one without its first start): nothing changes, the first start comes.
    #[test]
    fn without_a_used_mobile_view_nothing_changes() {
        let files = TestDir::new("mobile-carry-none");
        let view = files.join("handheld");
        std::fs::create_dir_all(&view).unwrap();
        assert_eq!(carry(&view, &files, ""), Carried::default());
        assert!(!view.join(NOTE).exists() && !view.join(crate::settings::FILE).exists());
        std::fs::write(files.join("launcher.json"), r#"{"core_catalog_url":"https://x"}"#).unwrap();
        assert_eq!(carry(&view, &files, ""), Carried::default());
        assert!(!view.join(crate::settings::FILE).exists(), "no first start skipped");
    }
}
