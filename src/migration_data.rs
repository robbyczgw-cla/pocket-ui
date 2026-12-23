//! What a data file may carry to another device: the one filter in front of every data file that moves between two
//! Pockets, for the Web Companion's migration bundle (export and restore) and for the import from another card.
//!
//! pocket-ui reads its own files tolerantly: a `settings.json` from a newer version keeps working because fields it does
//! not know are skipped. A file that leaves the device can't be passed on that way, because whatever a script, a hand edit
//! or an old build once wrote into it (a Wi-Fi password, an account token) would go along. So a file is read into the type
//! pocket-ui itself uses for it, and only the fields that type knows are written again, at every depth ([`clean`]).
//! `game-settings/` and `core-options/` are stricter already: one unknown key refuses the file
//! (`migration::validate_settings_subdir_bytes`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::de::{DeserializeOwned, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::android_save_mirror::VIEW_SETTINGS_FILES;

/// Files that move to another Pocket but not into Android's save mirror, which copies whole files and would put an older
/// history over a newer one: the first-seen days and the play log.
const MOVED_ONLY_FILES: &[&str] = &["first-seen.tsv", crate::play_log::FILE];

/// The files directly in the data folder that a migration may carry.
pub fn top_level_files() -> impl Iterator<Item = &'static str> {
    VIEW_SETTINGS_FILES.iter().chain(MOVED_ONLY_FILES).copied()
}

/// Whether `rel` names a file whose contents pass through [`clean`]: the top-level files and a frame pack's `pack.json`.
pub fn is_cleaned(rel: &str) -> bool {
    top_level_files().any(|f| f.eq_ignore_ascii_case(rel)) || is_frame_pack(rel)
}

/// `frames/<pack>/pack.json`, the only JSON file pocket-ui reads below `frames/`.
pub fn is_frame_pack(rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    matches!(parts.as_slice(), [frames, pack, file]
        if frames.eq_ignore_ascii_case("frames") && !pack.is_empty() && file.eq_ignore_ascii_case("pack.json"))
}

#[derive(Serialize, Deserialize)]
struct Haptics {
    #[serde(default)]
    menu: Option<bool>,
    #[serde(default)]
    step: Option<u8>,
    #[serde(default)]
    games: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct ShelfSpace {
    #[serde(default)]
    limit: Option<u32>,
    #[serde(default)]
    shelf: Vec<PathBuf>,
}

/// The contents of the data file `rel` as they may leave for, or arrive on, another device: everything pocket-ui knows,
/// nothing else. A file that holds nothing unknown comes back byte for byte. An error says why the file is not what its name
/// says.
pub fn clean(rel: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let low = rel.to_ascii_lowercase();
    if is_frame_pack(&low) {
        return clean_json(bytes, typed::<crate::bezel::Pack>);
    }
    match low.as_str() {
        "first-seen.tsv" => {
            crate::first_seen::validate_tsv(std::str::from_utf8(bytes).map_err(|_| "not valid UTF-8".to_string())?)?;
            Ok(bytes.to_vec())
        }
        crate::play_log::FILE => crate::play_log::portable(bytes),
        "settings.json" => clean_json(bytes, settings),
        "favorites.json" => clean_json(bytes, typed::<Vec<crate::favorites::Favorite>>),
        "recents.json" => clean_json(bytes, typed::<Vec<crate::recents::Recent>>),
        "library.json" => clean_json(bytes, |raw| {
            let known = crate::library_meta::LibraryMeta::known_json(raw).map_err(|e| e.to_string())?;
            Ok(keep_known(raw, known))
        }),
        "sounds.json" => clean_json(bytes, |raw| {
            let cfg: crate::ui_sound::Config = read(raw)?;
            if cfg.volume > crate::ui_sound::MAX_VOLUME {
                return Err("volume is out of range".into());
            }
            typed::<crate::ui_sound::Config>(raw)
        }),
        "haptics.json" => clean_json(bytes, |raw| {
            object(raw)?;
            if read::<Haptics>(raw)?.step.is_some_and(|s| s > 3) {
                return Err("haptics step is out of range".into());
            }
            typed::<Haptics>(raw)
        }),
        "curator.json" => clean_json(bytes, |raw| {
            let mut out = typed::<crate::curator::prefs::Prefs>(raw)?;
            keep_old_key(raw, &mut out, "pixel_live", |v| v.is_boolean().then(|| v.clone()));
            Ok(out)
        }),
        "shelf_space.json" => clean_json(bytes, |raw| {
            object(raw)?;
            if read::<ShelfSpace>(raw)?.limit.is_some_and(|l| l == 0 || l > crate::shelf_space::MOST) {
                return Err("shelf limit is out of range".into());
            }
            typed::<ShelfSpace>(raw)
        }),
        // Both are keyed by nothing but games' paths, so a type can't tell a stray field from an entry: a path has a folder.
        "softpatches.json" => clean_json(bytes, |raw| {
            let mut map: BTreeMap<String, String> = read(raw)?;
            map.retain(|game, _| game.contains('/'));
            serde_json::to_value(map).map_err(|e| e.to_string())
        }),
        "fallback.json" => clean_json(bytes, |raw| {
            let mut games: Vec<String> = read(raw)?;
            games.retain(|game| game.contains('/'));
            serde_json::to_value(games).map_err(|e| e.to_string())
        }),
        "controllers.json" => clean_json(bytes, typed::<crate::pad::bindings::Profiles>),
        _ => Err("not on the migration data allowlist".into()),
    }
}

/// A `game-settings/` or `core-options/` file whose contents pass `check`, written anew from what was checked: a key that is
/// there twice, which a reader would see only one of, refuses it.
pub fn rewritten(bytes: &[u8], check: impl FnOnce(&[u8]) -> Result<(), String>) -> Result<Vec<u8>, String> {
    let Once(value) = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let out = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
    check(&out)?;
    Ok(out)
}

/// Whether a data file still says something once it is cleaned. One that held nothing but unknown fields is `{}` then, and
/// must not stand in the way of a sound one in another folder.
pub fn says_something(bytes: &[u8]) -> bool {
    fn full(v: &Value) -> bool {
        match v {
            Value::Object(m) => m.values().any(full),
            Value::Array(a) => a.iter().any(full),
            Value::Null => false,
            _ => true,
        }
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(v) => full(&v),
        Err(_) => !bytes.trim_ascii().is_empty(),
    }
}

fn read<T: DeserializeOwned>(raw: &Value) -> Result<T, String> {
    T::deserialize(raw).map_err(|e| e.to_string())
}

fn object(raw: &Value) -> Result<(), String> {
    raw.is_object().then_some(()).ok_or_else(|| "expected a JSON object".to_string())
}

/// `raw` through the type `T`: what `T` knows of it.
fn typed<T: DeserializeOwned + Serialize>(raw: &Value) -> Result<Value, String> {
    let known = serde_json::to_value(read::<T>(raw)?).map_err(|e| e.to_string())?;
    Ok(keep_known(raw, known))
}

/// `settings.json`. A value this version can't read falls back to its default, as when pocket-ui loads the file.
fn settings(raw: &Value) -> Result<Value, String> {
    object(raw)?;
    let mut s: crate::settings::Settings = read(raw)?;
    // Lists of the player's choices, where the type takes any key.
    s.console_colours.retain(|console, colour| crate::system_art::is_colour(console, colour));
    s.console_names.retain(|pair, name| crate::region_pairs::is_choice(pair, name));
    // An address with a login or a query in it may hold a password.
    for url in [&mut s.update_url, &mut s.store_url] {
        url.take_if(|u| u.contains(['@', '?']));
    }
    let text_size = serde_json::to_value(s.text_size).map_err(|e| e.to_string())?;
    let mut out = keep_known(raw, serde_json::to_value(s).map_err(|e| e.to_string())?);
    // Left out when it is this device's own size, which is not every device's: the choice has to be said.
    keep_old_key(raw, &mut out, "text_size", |_| Some(text_size));
    // Read once from old files and never written again (`Settings::load`): the other device still has to see them.
    keep_old_key(raw, &mut out, "big_shelf", |v| v.is_boolean().then(|| v.clone()));
    keep_old_key(raw, &mut out, "retro_colours", |v| {
        crate::palette::Colours::deserialize(v).ok().and_then(|c| serde_json::to_value(c).ok())
    });
    Ok(out)
}

/// Puts back a key the type reads but doesn't write, when the file has it and `value` finds it sound.
fn keep_old_key(raw: &Value, out: &mut Value, key: &str, value: impl FnOnce(&Value) -> Option<Value>) {
    if let (Some(v), Some(map)) = (raw.get(key).and_then(value), out.as_object_mut()) {
        map.insert(key.to_string(), v);
    }
}

/// `known` (what the type wrote again) without the defaults it filled in: a key missing in `raw` stays missing, so the other
/// device applies its own default. A key only `raw` has is unknown to the type, and gone.
fn keep_known(raw: &Value, known: Value) -> Value {
    match (raw, known) {
        (Value::Object(raw), Value::Object(known)) => {
            Value::Object(known.into_iter().filter_map(|(k, v)| raw.get(&k).map(|r| (k, keep_known(r, v)))).collect())
        }
        (Value::Array(raw), Value::Array(known)) if raw.len() == known.len() => {
            Value::Array(raw.iter().zip(known).map(|(r, v)| keep_known(r, v)).collect())
        }
        (_, known) => known,
    }
}

fn clean_json(bytes: &[u8], filter: impl FnOnce(&Value) -> Result<Value, String>) -> Result<Vec<u8>, String> {
    let Once(raw) = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    let kept = filter(&raw)?;
    if kept == raw {
        return Ok(bytes.to_vec());
    }
    serde_json::to_vec(&kept).map_err(|e| e.to_string())
}

/// A JSON value in which every object names each key once. `Value` alone keeps the last of two equal keys and would hide
/// the first, which is still in the file's bytes.
struct Once(Value);

impl<'de> Deserialize<'de> for Once {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Once;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Once, E> {
                Ok(Once(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Once, E> {
                Ok(Once(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Once, E> {
                Ok(Once(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Once, E> {
                Ok(Once(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> Result<Once, E> {
                Ok(Once(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Once, E> {
                Ok(Once(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Once, A::Error> {
                let mut out = Vec::new();
                while let Some(Once(v)) = seq.next_element()? {
                    out.push(v);
                }
                Ok(Once(Value::Array(out)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Once, A::Error> {
                let mut out = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let Once(v) = map.next_value()?;
                    if out.insert(key, v).is_some() {
                        return Err(serde::de::Error::custom("a key is there twice"));
                    }
                }
                Ok(Once(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cleaned(rel: &str, json: &Value) -> Value {
        serde_json::from_slice(&clean(rel, json.to_string().as_bytes()).unwrap_or_else(|e| panic!("{rel}: {e}"))).unwrap()
    }

    /// Adds a stray field to every object of the value, at every depth.
    fn stray(v: &mut Value) {
        match v {
            Value::Object(m) => {
                m.values_mut().for_each(stray);
                m.insert("wifi_password".into(), "CANARY".into());
            }
            Value::Array(a) => a.iter_mut().for_each(stray),
            _ => {}
        }
    }

    /// Every JSON file a migration carries, with real contents: what pocket-ui wrote comes through whole, and a field it
    /// doesn't know is gone wherever it was put. A new file on the list without a sample here fails the test.
    #[test]
    fn every_moved_file_keeps_its_own_fields_and_loses_every_other() {
        let game = "/storage/roms/gba/Pokémon (USA).gba";
        let settings = crate::settings::Settings {
            onboarded: true,
            cartridge: true,
            hidden_systems: vec!["nes".into()],
            console_colours: [("gba".to_string(), "pink".to_string())].into(),
            console_names: [("megadrive".to_string(), "genesis".to_string())].into(),
            update_url: Some("https://example.org/feed.json".into()),
            extras: crate::cozy_extras::Extras::default(),
            ..Default::default()
        };
        let samples: Vec<(&str, Value)> = vec![
            ("settings.json", serde_json::to_value(settings).unwrap()),
            ("sounds.json", serde_json::json!({"on": true, "volume": 4})),
            ("haptics.json", serde_json::json!({"menu": true, "step": 2, "games": false})),
            ("curator.json", serde_json::json!({"lens": true, "history": false, "shelves": [{"name": "Racing", "lens": {"picks": {}}, "pinned": false}]})),
            ("shelf_space.json", serde_json::json!({"limit": 20, "shelf": [game]})),
            ("softpatches.json", serde_json::json!({"gba/Pokémon (USA).gba": "none"})),
            ("controllers.json", serde_json::json!({"devices": {"pad": crate::pad::bindings::Layout::default()}})),
            ("fallback.json", serde_json::json!([game])),
            ("library.json", serde_json::json!({"version": 2, "games": {game: {"status": "completed", "rating": 4, "hidden": true, "note": "n"}}, "stickers": [{"id": 1, "name": "Couch"}]})),
            ("favorites.json", serde_json::json!([{"system": "gba", "name": "Pokémon", "path": game}])),
            ("recents.json", serde_json::json!([{"system": "gba", "name": "Pokémon", "path": game, "last_played": 1_760_000_000, "play_secs": 60}])),
            ("frames/night/pack.json", serde_json::json!({"name": "Night", "frames": [{"systems": ["gba"], "image": "gba.png", "hole": [1, 2, 3, 4]}]})),
        ];
        for name in VIEW_SETTINGS_FILES {
            assert!(samples.iter().any(|(n, _)| n == name), "{name} moves without a sample here");
        }
        for (name, own) in &samples {
            let bytes = serde_json::to_vec_pretty(own).unwrap();
            assert_eq!(clean(name, &bytes).unwrap(), bytes, "{name}: a clean file is not touched");
            let mut dirty = own.clone();
            stray(&mut dirty);
            // A stray field in a map of games or controllers has no valid value there: the whole file is refused.
            match clean(name, dirty.to_string().as_bytes()) {
                Ok(out) => {
                    assert!(!String::from_utf8_lossy(&out).contains("CANARY"), "{name}: {}", String::from_utf8_lossy(&out));
                    assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(), *own, "{name}: its own fields stay");
                }
                Err(_) => assert!(["library.json", "controllers.json", "curator.json"].contains(name), "{name} is refused"),
            }
            if let Value::Object(m) = own {
                let mut top = m.clone();
                for key in ["wifi_password", "ra_token", "romm_api_key", "account_email"] {
                    top.insert(key.into(), "CANARY".into());
                }
                assert_eq!(cleaned(name, &Value::Object(top)), *own, "{name}: fields put beside its own");
            }
        }
    }

    #[test]
    fn an_address_with_a_login_stays_behind() {
        for url in ["https://CANARY@example.org/feed.json", "https://example.org/feed.json?key=CANARY"] {
            let got = cleaned("settings.json", &serde_json::json!({"update_url": url, "store_url": url, "onboarded": true}));
            assert_eq!(got, serde_json::json!({"onboarded": true}));
        }
    }

    #[test]
    fn a_twice_named_key_can_not_carry_its_first_value_out() {
        for json in [r#"{"theme":"CANARY","theme":"shelf"}"#, r#"{"dock":{"a":"CANARY","a":1}}"#] {
            assert!(clean("settings.json", json.as_bytes()).is_err(), "{json}");
        }
    }

    /// Fields that are only read, or left out at this device's default, still reach the other device.
    #[test]
    fn settings_from_older_versions_arrive_with_their_choices() {
        let default_size = serde_json::to_value(crate::text_size::TextSize::default()).unwrap();
        let old = serde_json::json!({"big_shelf": true, "retro_colours": crate::palette::Colours::default(), "text_size": default_size, "wifi_password": "CANARY"});
        let got = cleaned("settings.json", &old);
        for key in ["big_shelf", "retro_colours", "text_size"] {
            assert_eq!(got[key], old[key], "{key}");
        }
        assert_eq!(got.as_object().unwrap().len(), 3, "no default is filled in: {got}");
        // A curator.json without `just_play` follows its Lens (`Prefs::load`): the missing key stays missing.
        let got = cleaned("curator.json", &serde_json::json!({"lens": false, "pixel_live": true, "token": "CANARY"}));
        assert_eq!(got, serde_json::json!({"lens": false, "pixel_live": true}));
    }

    #[test]
    fn files_off_the_list_and_files_that_are_something_else_are_refused() {
        for (name, body) in [
            ("romm.json", "{}"),
            ("frames/night/layout.json", "{}"),
            ("settings.json", "[]"),
            ("settings.json", "{"),
            ("sounds.json", r#"{"volume":99}"#),
            ("haptics.json", r#"{"step":9}"#),
            ("shelf_space.json", r#"{"limit":0}"#),
            ("play-log.bin", "not a log"),
            ("first-seen.tsv", "nothing"),
        ] {
            assert!(clean(name, body.as_bytes()).is_err(), "{name} {body}");
        }
    }

    #[test]
    fn a_file_with_nothing_left_in_it_says_nothing() {
        for empty in ["{}", "[]", "null", r#"{"a":{},"b":[null,{}]}"#, "", " \n"] {
            assert!(!says_something(empty.as_bytes()), "{empty:?}");
        }
        for full in [r#"{"a":false}"#, "[0]", r#"{"a":{"b":""}}"#, "2026-10-01\tgba/A.gba"] {
            assert!(says_something(full.as_bytes()), "{full:?}");
        }
        assert!(!says_something(&clean("settings.json", br#"{"wifi_password":"x"}"#).unwrap()));
    }
}
