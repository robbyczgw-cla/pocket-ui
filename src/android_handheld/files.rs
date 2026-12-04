//! File boundaries of the Android handheld Activity, shared with the host rule.
//! Activity/JNI callbacks still own when these functions run; this module owns
//! their actual file reads and the picture handed to the existing eject scene.
use std::path::{Path, PathBuf};

pub fn launcher_json(data: &Path) -> String {
    std::fs::read_to_string(data.join("launcher.json")).unwrap_or_default()
}

pub fn channel_url(json: &str, built_in: &str) -> String {
    if built_in.is_empty() {
        serde_json::from_str::<serde_json::Value>(json).ok().and_then(|v| v["core_catalog_url"].as_str().map(str::to_string)).unwrap_or_default()
    } else {
        built_in.to_string()
    }
}

/// Settings › System › View to the Mobile view (walk 03.12.2026, item 4): that view keeps its own choices in launcher.json and
/// had its own first start (language and look again) as if pocket-ui were new. Before the switch the handheld's choices go
/// into launcher.json, and the Mobile view's first start keeps only its games-folder step (`setup_carried`): Android asks
/// that view for its folder itself. A Mobile view set up before keeps its own choices: `None`, nothing to write.
/// The file as the Mobile view reads it: a cut-off launcher.json is its last good copy (`launcher.json.bak`), so a set-up
/// Mobile view whose file broke is never taken for a new one (review 03.12.2026).
pub fn carry_setup_to_mobile_in(files: &Path, s: &crate::settings::Settings) -> std::io::Result<bool> {
    let path = files.join("launcher.json");
    let launcher = crate::fsutil::read_json_or_backup::<serde_json::Value>(&path).map(|v| v.to_string()).unwrap_or_default();
    match carry_setup_to_mobile(&launcher, s) {
        Some(json) => crate::fsutil::write_atomic(&path, json.as_bytes()).map(|_| true),
        None => Ok(false),
    }
}

pub fn carry_setup_to_mobile(launcher: &str, s: &crate::settings::Settings) -> Option<String> {
    let mut v: serde_json::Value = serde_json::from_str(launcher).ok().filter(serde_json::Value::is_object).unwrap_or_else(|| serde_json::json!({}));
    if v["onboarding_done"].as_bool() == Some(true) {
        return None;
    }
    let light = crate::appearance::wants_light_now(s.appearance);
    let cozy = s.animations_or_default() == crate::settings::Animations::Cozy;
    let carried = serde_json::json!({
        "language": s.language,
        "theme": s.theme,
        "light": light,
        "cozy": cozy,
        "colours": s.colours,
        "font": s.font,
        "retro_colours": s.retro_colours,
        "gba_model": s.gba_model,
        "prompts": s.prompts,
        "motion": s.motion,
        "text_size": s.text_size,
        "extras": s.extras,
        "onboarding_step": 2,
        "setup_carried": true,
    });
    let map = v.as_object_mut()?;
    for (key, value) in carried.as_object()? {
        if !value.is_null() {
            map.insert(key.clone(), value.clone());
        }
    }
    map.remove("german");
    serde_json::to_string(&v).ok()
}

pub fn system_list(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The generated list is replaced only when different, preserving its library
/// cache on an ordinary Activity return. `true` means a replacement was written.
pub fn keep_system_list(path: &Path, systems: &str) -> std::io::Result<bool> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(systems) {
        return Ok(false);
    }
    std::fs::write(path, systems)?;
    Ok(true)
}

/// The interrupted process's note is consumed even when unreadable, exactly as
/// the Activity previously did before deciding whether it still owns a session.
pub fn take_playing_note(path: &Path) -> Option<serde_json::Value> {
    let note = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str(&s).ok());
    let _ = std::fs::remove_file(path);
    note
}

#[derive(Debug, PartialEq)]
pub struct ResumedGame {
    pub path: PathBuf,
    pub system: String,
    pub name: String,
}

/// The game a note names, with the name's default for notes written before it had one; None without a path or a system
/// (a damaged note must not put an empty row on the list, which keeps 20 and would drop a real one).
pub fn resumed_game(note: &serde_json::Value) -> Option<ResumedGame> {
    let path = PathBuf::from(note["path"].as_str().filter(|p| !p.is_empty())?);
    let system = note["system"].as_str().filter(|s| !s.is_empty())?.to_string();
    let name = note["name"].as_str().map(str::to_string).unwrap_or_else(|| crate::library::display_name(path.file_stem().and_then(|s| s.to_str()).unwrap_or_default()));
    Some(ResumedGame { path, system, name })
}

/// A note's game, or None for a missing or unusable note (an unusable one is consumed, as before).
fn note_game(note_path: &Path) -> Option<(ResumedGame, u64)> {
    let note = std::fs::read_to_string(note_path).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
    let game = note.as_ref().and_then(|n| Some((resumed_game(n)?, n["at"].as_u64().unwrap_or(0))));
    if game.is_none() {
        let _ = std::fs::remove_file(note_path);
    }
    game
}

/// The game the last process ended in (an app update, Android ending it, a crash): back on top of the recents for
/// Continue with the play time it already had. The note only says when the game started, and the wall clock since then
/// counts power-off and idle hours too (0.5.1 → 0.8.0: "214 h 23 min"), so no time is added and History keeps the start
/// open (a session without time, `play_log`). The list is on the card before the note goes; a failed write keeps it.
pub fn recover_playing(note_path: &Path, recents: &mut crate::recents::Recents) -> Option<ResumedGame> {
    let (game, _) = note_game(note_path)?;
    recents.note(&game.system, &game.name, &game.path, 0);
    match recents.write() {
        Ok(()) => { let _ = std::fs::remove_file(note_path); }
        Err(e) => eprintln!("recents: not saved after an interrupted game, its note stays: {e}"),
    }
    Some(game)
}

/// Where notes no start has recovered yet wait (their save failed): one file each, named by the game's start, oldest first.
fn parked_dir(note_path: &Path) -> PathBuf {
    note_path.with_file_name("android-playing-parked")
}

/// At most this many parked notes are kept (the newest).
const PARKED_KEEP: usize = 8;

fn parked_notes(note_path: &Path) -> Vec<PathBuf> {
    let mut notes: Vec<PathBuf> = std::fs::read_dir(parked_dir(note_path)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
    notes.sort();
    notes
}

/// Before a launch writes its note, and when a start couldn't save: a note still there is a game a process ended in whose
/// recovery isn't on the card yet (a full data partition). It joins the parked ones, never replacing one; a rename needs
/// no free space.
pub fn park_unrecovered_note(note_path: &Path) {
    if !note_path.exists() {
        return;
    }
    let at = std::fs::read_to_string(note_path).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|n| n["at"].as_u64()).unwrap_or(0);
    let dir = parked_dir(note_path);
    let _ = std::fs::create_dir_all(&dir);
    let mut n = 0;
    let to = loop {
        let to = dir.join(format!("{at:020}-{n}.json"));
        if !to.exists() { break to; }
        n += 1;
    };
    if let Err(e) = std::fs::rename(note_path, &to) {
        eprintln!("recents: an unrecovered game's note could not be kept: {e}");
    }
    let notes = parked_notes(note_path);
    for old in &notes[..notes.len().saturating_sub(PARKED_KEEP)] {
        let _ = std::fs::remove_file(old);
    }
}

/// The Activity's cold start, before `main` builds the shelf: the games this view's last processes ended in come back,
/// then the Mobile view's history (`take_mobile_history`, whose import trims the list to 20). Parked notes (older,
/// unsaved recoveries) come in at their start's time without time added; the newest one is Continue with the time it had,
/// also when an imported entry is later (a clock set back). Saved once; the notes go when that write works, else with
/// the first later save of this list that does (`Recents::forget_after_save`), and the list handed to the shelf
/// (`keep_for_app`) has the games either way. The count is the Mobile view's games.
pub fn startup_recents(data: &Path, launcher: &str, systems: &str) -> (crate::recents::Recents, usize) {
    let note_path = data.join("android-playing.json");
    let mut recents = crate::recents::Recents::load(data);
    let parked = parked_notes(&note_path);
    for (g, at) in parked.iter().filter_map(|p| note_game(p)) {
        recents.take_over(&g.system, &g.name, &g.path, at, 0);
    }
    let newest = note_game(&note_path);
    let mut row = None;
    if let Some((g, _)) = &newest {
        recents.note(&g.system, &g.name, &g.path, 0);
        row = recents.list.first().cloned();
    }
    let taken = crate::android_handheld::take_mobile_history(&mut recents, data, launcher, systems);
    if let Some(kept) = row {
        let mut row = recents.list.iter().position(|r| r.path == kept.path).map_or(kept, |i| recents.list.remove(i));
        if let Some(later) = recents.list.iter().map(|r| r.last_played).max().filter(|&t| t >= row.last_played) {
            row.last_played = later + 1;
        }
        recents.list.insert(0, row);
        recents.list.truncate(crate::recents::KEEP);
    }
    if !parked.is_empty() || newest.is_some() || taken > 0 {
        // Every note waits parked for the save that has its game; none is lost to the next launch's note.
        park_unrecovered_note(&note_path);
        recents.forget_after_save(parked_notes(&note_path));
        if let Err(e) = recents.write() {
            eprintln!("recents: not saved at start, the notes of interrupted games wait for the next save: {e}");
        }
    }
    (recents, taken)
}

static FOR_APP: std::sync::Mutex<Option<crate::recents::Recents>> = std::sync::Mutex::new(None);

/// The list `startup_recents` made, for `main` to build the shelf from (and save with its next save) in place of the
/// card's copy, which lacks the recovered game when the write failed.
pub fn keep_for_app(recents: crate::recents::Recents) {
    *FOR_APP.lock().unwrap_or_else(|p| p.into_inner()) = Some(recents);
}

/// `keep_for_app`'s list once; None elsewhere (Linux, tests).
pub fn take_for_app() -> Option<crate::recents::Recents> {
    FOR_APP.lock().unwrap_or_else(|p| p.into_inner()).take()
}

/// Restore the player's last picture into its old window. A missing/damaged
/// PNG returns None, so begin_eject takes its existing shelf-without-picture path.
pub fn return_frame(note: &crate::eject::LastPicture, window: Option<(u32, u32)>) -> Option<crate::image::Image> {
    if !note.saved { return None; }
    let picture = crate::image::load_png(note.picture.as_deref()?)?;
    let (ww, wh) = window.filter(|s| *s == note.window).unwrap_or(note.window);
    let (x, y, w, h) = note.rect.filter(|r| r.2 > 0 && r.3 > 0).unwrap_or((0, 0, ww as i32, wh as i32));
    let mut screen = crate::image::Image { w: ww, h: wh, px: vec![0; (ww * wh) as usize] };
    let scaled = crate::launch_picture::scaled(&picture, w as u32, h as u32);
    for row in 0..scaled.h as i32 {
        let sy = y + row;
        if sy < 0 || sy >= wh as i32 { continue; }
        for col in 0..scaled.w as i32 {
            let sx = x + col;
            if sx >= 0 && sx < ww as i32 {
                screen.px[(sy as u32 * ww + sx as u32) as usize] = scaled.px[(row as u32 * scaled.w + col as u32) as usize];
            }
        }
    }
    Some(screen)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    const NOW: u64 = 1794139290;
    const ROM: &str = "/storage/emulated/0/ROMs/gb/Reader Rule Game (World).gb";
    const DOCUMENT: &str = "com.android.externalstorage.documents:primary:ROMs/gb/Reader Rule Game (World).gb";
    const SYSTEMS: &str = "<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>/storage/emulated/0/ROMs/gb</path><extension>.gb</extension><command>true</command></system></systemList>";

    fn put(path: &Path, bytes: Option<Vec<u8>>) {
        let _ = std::fs::remove_file(path);
        if let Some(bytes) = bytes { std::fs::write(path, bytes).unwrap(); }
    }

    fn launcher_seed() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "gameboy_gambatte":true,"core_catalog_url":"https://example.invalid/reader-cores.json",
            "played":{(DOCUMENT):NOW-90},"play_secs":{(DOCUMENT):90}
        })).unwrap()
    }

    fn history_words(data: &Path, launcher: &str, systems: &str) -> (usize, String) {
        let mut recents = crate::recents::Recents::load(data);
        let changed = crate::android_handheld::take_mobile_history(&mut recents,data,launcher,systems);
        let words = crate::recents::played_line(recents.list.first());
        (changed, words)
    }

    #[test]
    fn file_source_rule_handheld_activity_files() {
        let d = TestDir::new("handheld-activity-file-rule");
        let launcher = d.join("launcher.json");
        for (label,bytes) in crate::file_faults::faults(&launcher_seed()) {
            let data = d.join(format!("launcher-{label}"));std::fs::create_dir_all(&data).unwrap();
            put(&launcher,bytes);
            let json = launcher_json(&d);
            let channel = channel_url(&json,"");
            let (changed,words) = history_words(&data,&json,SYSTEMS);
            assert!(!words.trim().is_empty(),"{label}: history has no words");
            if label == "valid" {assert!(crate::play_route::gambatte_from_json(&json));assert_eq!(channel,"https://example.invalid/reader-cores.json");assert_eq!(changed,1);assert!(words.starts_with("Last played"));}
            assert_eq!(channel_url(&json,"https://example.invalid/bundled.json"),"https://example.invalid/bundled.json");
        }
        let es = d.join("es_systems.cfg");
        let json = String::from_utf8(launcher_seed()).unwrap();
        for (label,bytes) in crate::file_faults::faults(SYSTEMS.as_bytes()) {
            let data = d.join(format!("systems-{label}"));std::fs::create_dir_all(&data).unwrap();
            put(&es,bytes);
            let text = system_list(&es);
            let (changed,words) = history_words(&data,&json,&text);
            assert!(!words.trim().is_empty());
            if label == "valid" {assert_eq!(changed,1);assert_eq!(text,SYSTEMS);}
            let replaced = keep_system_list(&es,SYSTEMS).unwrap();
            if label == "valid" {assert!(!replaced,"a recognised generated list must retain its cache stamp");}
            assert_eq!(system_list(&es),SYSTEMS,"{label}: generated system list must be readable again");
        }
        let playing = d.join("android-playing.json");
        for with_name in [true,false] {
            let mut seed = serde_json::json!({"path":ROM,"system":"gb","at":NOW-90});
            if with_name {seed["name"] = "Handheld Reader Game".into();}
            for (label,bytes) in crate::file_faults::faults(&serde_json::to_vec(&seed).unwrap()) {
                put(&playing,bytes);
                let note = take_playing_note(&playing);
                assert!(!playing.exists(),"{label}: interrupted session is consumed once");
                let data = d.join(format!("playing-{with_name}-{label}"));std::fs::create_dir_all(&data).unwrap();
                let mut recents = crate::recents::Recents::load(&data);
                if let Some(note) = note {
                    let Some(game) = resumed_game(&note) else {assert_ne!(label,"valid","valid playing note names its game");continue;};
                    if label == "valid" {assert_eq!(game.path,Path::new(ROM));assert_eq!(game.system,"gb");assert_eq!(game.name,if with_name {"Handheld Reader Game"}else{"Reader Rule Game"});}
                    recents.note(&game.system,&game.name,&game.path,0);
                } else if label == "valid" {panic!("valid playing note was not read");}
                assert!(!crate::recents::played_line(recents.list.first()).trim().is_empty(),"{label}: returning shelf history has no words");
            }
        }
    }

    #[test]
    fn file_source_rule_handheld_return_picture() {
        let d = TestDir::new("handheld-return-picture-file-rule");let png = d.join("return.png");
        let mut seed = Vec::new();
        {let mut enc=png::Encoder::new(&mut seed,2,2);enc.set_color(png::ColorType::Rgb);enc.write_header().unwrap().write_image_data(&[40,80,120].repeat(4)).unwrap();}
        let note = crate::eject::LastPicture {key:"reader-game".into(),picture:Some(png.clone()),rect:Some((1,1,2,2)),window:(6,4),saved:true,at_ms:NOW*1000};
        let json = serde_json::to_vec(&note).unwrap();let note_path=crate::eject::LastPicture::path(&d);
        for mutate_picture in [false,true] {
            for (label,bytes) in crate::file_faults::faults(if mutate_picture {&seed}else{&json}) {
                std::fs::write(&png,&seed).unwrap();std::fs::write(&note_path,&json).unwrap();
                put(if mutate_picture {&png}else{&note_path},bytes);
                let got = crate::eject::LastPicture::take(&d,NOW*1000+1).and_then(|n|return_frame(&n,Some((6,4))));
                if label == "valid" {let frame=got.as_ref().expect("valid retained picture reaches the return compositor");assert_eq!((frame.w,frame.h),(6,4));assert_eq!(frame.px.iter().filter(|&&p|p==0x285078).count(),4);assert_eq!(frame.px[7],0x285078);}
                if let Some(frame)=got {assert_eq!(frame.px.len(),(frame.w*frame.h)as usize);}
                // No picture takes the existing shelf scene, never an absent scene.
                let way=crate::eject::Way::new(crate::eject::Screen::Lcd,false,false);
                assert!(matches!(way.moment(std::time::Duration::ZERO),crate::eject::Moment::Shelf{..}));
            }
        }
    }

    const FZERO: &str = "/storage/emulated/0/ROMs/gb/F-Zero (USA).gb";

    fn seed_recents(data: &Path, rows: &[(&str, &str, u64)]) {
        let mut r = crate::recents::Recents::load(data);
        for (i, (name, path, secs)) in rows.iter().enumerate().rev() {
            r.note("gb", name, Path::new(path), *secs);
            r.list[0].last_played = NOW - 1000 * (i as u64 + 1);
        }
        r.save();
    }

    #[test]
    fn recovered_recent_survives_restart_without_mobile_history() {
        let d = TestDir::new("handheld-recovered-recent");
        seed_recents(&d, &[("Older One", "/storage/emulated/0/ROMs/gb/Older One.gb", 600), ("Older Two", "/storage/emulated/0/ROMs/gb/Older Two.gb", 300)]);
        let playing = d.join("android-playing.json");
        std::fs::write(&playing, serde_json::json!({"path":FZERO,"system":"gb","name":"F-Zero","at":NOW-90}).to_string()).unwrap();
        let mut recents = crate::recents::Recents::load(&d);
        assert!(recover_playing(&playing, &mut recents).is_some());
        // No Mobile view history comes in, no game ends: the app is replaced (update, kill) right here.
        drop(recents);
        let back = crate::recents::Recents::load(&d);
        let names: Vec<&str> = back.list.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["F-Zero", "Older One", "Older Two"], "the interrupted game stays on Continue after a restart");
        assert_eq!(back.list[1].play_secs, 600);
        assert_eq!(back.list[2].play_secs, 300);
        assert!(!playing.exists(), "a saved recovery consumes the note");
    }

    #[test]
    fn stale_playing_note_preserves_measured_play_time() {
        let d = TestDir::new("handheld-stale-playing-note");
        let prior = 3 * 3600 + 20 * 60;
        seed_recents(&d, &[("F-Zero", FZERO, prior), ("Older One", "/storage/emulated/0/ROMs/gb/Older One.gb", 600)]);
        let playing = d.join("android-playing.json");
        let at = crate::recents::now_secs() - (214 * 3600 + 23 * 60);
        std::fs::write(&playing, serde_json::json!({"path":FZERO,"system":"gb","name":"F-Zero","at":at}).to_string()).unwrap();
        let mut recents = crate::recents::Recents::load(&d);
        let game = recover_playing(&playing, &mut recents).expect("the note names a game");
        assert_eq!(game.path, Path::new(FZERO));
        assert_eq!(recents.list[0].name, "F-Zero");
        assert_eq!(recents.list[0].play_secs, prior, "only the launch time is known: no power-off hours are added");
        let line = crate::recents::played_line(recents.list.first());
        assert!(!line.contains("214"), "no invented play time on the shelf: {line}");
        drop(recents);
        assert_eq!(crate::recents::Recents::load(&d).list[0].play_secs, prior);
    }

    fn fillers(n: usize) -> Vec<(String, String, u64)> {
        (0..n).map(|i| (format!("Filler {i:02}"), format!("/storage/emulated/0/ROMs/gb/Filler {i:02}.gb"), 60)).collect()
    }

    fn seed_owned(data: &Path, rows: &[(String, String, u64)]) {
        let rows: Vec<(&str, &str, u64)> = rows.iter().map(|(n, p, s)| (n.as_str(), p.as_str(), *s)).collect();
        seed_recents(data, &rows);
    }

    #[test]
    fn first_recovery_launch_shows_the_game_on_continue() {
        let d = TestDir::new("handheld-first-recovery-launch");
        std::fs::write(d.join("android-playing.json"), serde_json::json!({"path":FZERO,"system":"gb","name":"F-Zero","at":NOW-90}).to_string()).unwrap();
        // A fresh list (no game ended in this view yet) and no Mobile view history: the cold start before the shelf.
        let (recents, _) = startup_recents(&d, "", SYSTEMS);
        assert_eq!(recents.list.first().map(|r| r.name.as_str()), Some("F-Zero"), "the list the shelf is built from has the game");
        // `main` builds Home's Continue from the list on the card.
        let shelf = crate::recents::Recents::load(&d);
        assert_eq!(shelf.list.first().map(|r| r.path.as_path()), Some(Path::new(FZERO)), "the first shelf of this launch continues the interrupted game");
        assert!(!d.join("android-playing.json").exists());
    }

    #[test]
    fn damaged_playing_note_keeps_every_recent() {
        let d = TestDir::new("handheld-damaged-playing-note");
        let rows = fillers(20);
        seed_owned(&d, &rows);
        let before: Vec<PathBuf> = crate::recents::Recents::load(&d).list.iter().map(|r| r.path.clone()).collect();
        assert_eq!(before.len(), 20);
        let playing = d.join("android-playing.json");
        for damaged in ["{}", "null", "[]", "{\"path\":\"\",\"system\":\"gb\",\"at\":1}", "{\"path\":\"/storage/emulated/0/ROMs/gb/X.gb\",\"at\":1}", "{\"system\":\"gb\",\"at\":1}"] {
            std::fs::write(&playing, damaged).unwrap();
            let mut recents = crate::recents::Recents::load(&d);
            assert!(recover_playing(&playing, &mut recents).is_none(), "{damaged}: no game named");
            let now: Vec<PathBuf> = recents.list.iter().map(|r| r.path.clone()).collect();
            assert_eq!(now, before, "{damaged}: a damaged note puts no empty row on the list");
            let saved: Vec<PathBuf> = crate::recents::Recents::load(&d).list.iter().map(|r| r.path.clone()).collect();
            assert_eq!(saved, before, "{damaged}");
            assert!(!playing.exists(), "{damaged}: an unusable note is consumed");
        }
    }

    #[test]
    fn cold_start_mobile_import_keeps_interrupted_game_time() {
        let d = TestDir::new("handheld-cold-start-mobile-import");
        // A full list whose last (20th) row is the game the process ended in, with its measured time.
        let mut rows = fillers(19);
        rows.push(("F-Zero".into(), FZERO.into(), 5000));
        seed_owned(&d, &rows);
        std::fs::write(d.join("android-playing.json"), serde_json::json!({"path":FZERO,"system":"gb","name":"F-Zero","at":NOW-90}).to_string()).unwrap();
        // The Mobile view played a game newer than all of them: its import alone would push F-Zero off the list.
        let launcher = String::from_utf8(launcher_seed()).unwrap();
        let (recents, taken) = startup_recents(&d, &launcher, SYSTEMS);
        assert_eq!(taken, 1);
        let fzero = recents.list.iter().find(|r| r.path == Path::new(FZERO)).expect("the interrupted game stays on the list");
        assert_eq!(fzero.play_secs, 5000, "its measured play time is kept");
        assert_eq!(recents.list[0].path, Path::new(FZERO), "Continue is the interrupted game");
        assert_eq!(crate::recents::Recents::load(&d).list[0].play_secs, 5000);
    }

    /// recents.json can't be written (a full data partition): its backup still reads, as the card would.
    fn block_recents(data: &Path) {
        let file = data.join("recents.json");
        std::fs::rename(&file, data.join("recents.json.held")).unwrap();
        std::fs::create_dir_all(file.join("full")).unwrap();
    }

    fn unblock_recents(data: &Path) {
        std::fs::remove_dir_all(data.join("recents.json")).unwrap();
        std::fs::rename(data.join("recents.json.held"), data.join("recents.json")).unwrap();
    }

    #[test]
    fn failed_recovery_save_survives_next_launch_and_restart() {
        let d = TestDir::new("handheld-failed-recovery-save");
        seed_recents(&d, &[("F-Zero", FZERO, 5000), ("Older One", "/storage/emulated/0/ROMs/gb/Older One.gb", 600)]);
        let now = crate::recents::now_secs();
        let playing = d.join("android-playing.json");
        std::fs::write(&playing, serde_json::json!({"path":FZERO,"system":"gb","name":"F-Zero","at":now-90}).to_string()).unwrap();
        // A row above F-Zero (played before it was started), so a lost recovery shows.
        let mut r = crate::recents::Recents::load(&d);
        r.note("gb", "Newer One", Path::new("/storage/emulated/0/ROMs/gb/Newer One.gb"), 60);
        r.list[0].last_played = now - 600;
        r.save();
        block_recents(&d);
        let (recents, _) = startup_recents(&d, "", SYSTEMS);
        assert_eq!(recents.list[0].path, Path::new(FZERO), "the list handed to the shelf has the recovered game");
        // The player starts another game: its launch writes its own note, the process goes down in it.
        park_unrecovered_note(&playing);
        std::fs::write(&playing, serde_json::json!({"path":ROM,"system":"gb","name":"Second Game","at":now-30}).to_string()).unwrap();
        drop(recents);
        unblock_recents(&d);
        let (back, _) = startup_recents(&d, "", SYSTEMS);
        let paths: Vec<&Path> = back.list.iter().map(|r| r.path.as_path()).collect();
        assert_eq!(paths[0], Path::new(ROM), "Continue is the game played last");
        let fzero = back.list.iter().find(|r| r.path == Path::new(FZERO)).expect("the first interrupted game is kept");
        assert_eq!(fzero.play_secs, 5000);
        assert_eq!(paths[1], Path::new(FZERO), "the first interrupted game right below it");
        let saved = crate::recents::Recents::load(&d);
        assert_eq!(saved.list.iter().map(|r| r.path.as_path()).collect::<Vec<_>>(), paths, "and saved");
        assert!(!playing.exists());
    }

    #[test]
    fn mobile_entry_after_clock_step_back_keeps_recovered_game_first() {
        let d = TestDir::new("handheld-clock-step-back");
        let mut rows = fillers(19);
        rows.push(("F-Zero".into(), FZERO.into(), 5000));
        seed_owned(&d, &rows);
        std::fs::write(d.join("android-playing.json"), serde_json::json!({"path":FZERO,"system":"gb","name":"F-Zero","at":NOW-90}).to_string()).unwrap();
        // The clock went back after the Mobile view played: its entry is later than this start's now.
        let later = crate::recents::now_secs() + 3600;
        let launcher = serde_json::json!({"played":{(DOCUMENT):later},"play_secs":{(DOCUMENT):90}}).to_string();
        let (recents, taken) = startup_recents(&d, &launcher, SYSTEMS);
        assert_eq!(taken, 1);
        assert_eq!(recents.list[0].path, Path::new(FZERO), "Continue stays the interrupted game");
        assert_eq!(recents.list[0].play_secs, 5000);
        assert!(recents.list.iter().any(|r| r.path == Path::new(ROM)), "the Mobile view's game comes in too");
        assert_eq!(crate::recents::Recents::load(&d).list[0].path, Path::new(FZERO));
    }

    fn interrupt(data: &Path, path: &str, name: &str, at: u64) {
        let playing = data.join("android-playing.json");
        park_unrecovered_note(&playing);
        std::fs::write(&playing, serde_json::json!({"path":path,"system":"gb","name":name,"at":at}).to_string()).unwrap();
    }

    const SECOND: &str = "/storage/emulated/0/ROMs/gb/Second Game.gb";
    const THIRD: &str = "/storage/emulated/0/ROMs/gb/Third Game.gb";
    const FILLER: &str = "/storage/emulated/0/ROMs/gb/Filler.gb";

    #[test]
    fn two_unsaved_recoveries_keep_every_game() {
        let d = TestDir::new("handheld-two-unsaved-recoveries");
        let now = crate::recents::now_secs();
        seed_recents(&d, &[("F-Zero", FZERO, 5000), ("Second Game", SECOND, 700), ("Third Game", THIRD, 300)]);
        // Played before all three were started: a lost recovery leaves its game below it.
        let mut r = crate::recents::Recents::load(&d);
        r.note("gb", "Filler", Path::new(FILLER), 60);
        r.list[0].last_played = now - 400;
        r.save();
        block_recents(&d);
        interrupt(&d, FZERO, "F-Zero", now - 300);
        drop(startup_recents(&d, "", SYSTEMS));
        interrupt(&d, SECOND, "Second Game", now - 200);
        drop(startup_recents(&d, "", SYSTEMS));
        interrupt(&d, THIRD, "Third Game", now - 100);
        unblock_recents(&d);
        let (back, _) = startup_recents(&d, "", SYSTEMS);
        let got: Vec<(&Path, u64)> = back.list.iter().map(|r| (r.path.as_path(), r.play_secs)).collect();
        assert_eq!(got, [(Path::new(THIRD), 300), (Path::new(SECOND), 700), (Path::new(FZERO), 5000), (Path::new(FILLER), 60)], "every interrupted game, newest first, times kept");
        let again = crate::recents::Recents::load(&d);
        assert_eq!(again.list.iter().map(|r| r.path.as_path()).collect::<Vec<_>>(), [Path::new(THIRD), Path::new(SECOND), Path::new(FZERO), Path::new(FILLER)]);
    }

    #[test]
    fn parked_note_goes_with_the_next_good_save() {
        let d = TestDir::new("handheld-parked-note-next-save");
        let now = crate::recents::now_secs();
        seed_recents(&d, &[("F-Zero", FZERO, 5000), ("Older One", "/storage/emulated/0/ROMs/gb/Older One.gb", 600)]);
        block_recents(&d);
        interrupt(&d, FZERO, "F-Zero", now - 300);
        let (mut recents, _) = startup_recents(&d, "", SYSTEMS);
        assert_eq!(recents.list[0].path, Path::new(FZERO));
        unblock_recents(&d);
        // The player starts another game; it ends normally (the note goes, the list is saved).
        interrupt(&d, SECOND, "Second Game", now - 100);
        let _ = take_playing_note(&d.join("android-playing.json"));
        recents.record("gb", "Second Game", Path::new(SECOND), 60);
        // Then takes F-Zero off the list.
        assert!(recents.remove(Path::new(FZERO)));
        drop(recents);
        let (back, _) = startup_recents(&d, "", SYSTEMS);
        let paths: Vec<&Path> = back.list.iter().map(|r| r.path.as_path()).collect();
        assert_eq!(paths, [Path::new(SECOND), Path::new("/storage/emulated/0/ROMs/gb/Older One.gb")], "an old note puts nothing back once the list was saved");
    }

    /// Walk 03.12.2026 item 4: Settings › System › View sent a handheld player into the Mobile view's own first start, which
    /// asked for language and look again. The handheld's choices go along; a Mobile view set up before keeps its own.
    #[test]
    fn switching_to_the_mobile_view_carries_the_handhelds_choices_and_keeps_a_mobile_setup() {
        let s = crate::settings::Settings {
            language: Some(crate::i18n::Lang::De),
            theme: crate::settings::Theme::Cabinet,
            appearance: crate::settings::Appearance::Light,
            animations: Some(crate::settings::Animations::Quick),
            ..Default::default()
        };
        for before in ["", "not json", r#"{"onboarding_step":1,"german":true,"favorites":["k"]}"#] {
            let v: serde_json::Value = serde_json::from_str(&carry_setup_to_mobile(before, &s).expect("a Mobile view not set up gets the choices")).unwrap();
            assert_eq!(v["language"], "de", "{before}");
            assert_eq!(v["theme"], "cabinet", "{before}");
            assert_eq!(v["light"], true, "{before}");
            assert_eq!(v["cozy"], false, "{before}");
            assert_eq!(v["onboarding_step"], 2, "only the games folder is asked: {before}");
            assert_eq!(v["setup_carried"], true, "{before}");
            assert!(v.get("german").is_none(), "the old language field would win over nothing, but goes: {before}");
        }
        let kept: serde_json::Value = serde_json::from_str(&carry_setup_to_mobile(r#"{"onboarding_step":1,"favorites":["k"]}"#, &s).unwrap()).unwrap();
        assert_eq!(kept["favorites"][0], "k", "the rest of the file stays");
        assert_eq!(carry_setup_to_mobile(r#"{"onboarding_done":true,"language":"en"}"#, &s), None, "a Mobile view set up before keeps its own choices");
        // Read as the Mobile view reads it: a cut-off file with a good backup is a set-up view, left alone (review 03.12.2026).
        let d = TestDir::new("carry-mobile");
        let file = d.join("launcher.json");
        let set_up = r#"{"onboarding_done":true,"favorites":["k"]}"#;
        std::fs::write(d.join("launcher.json.bak"), set_up).unwrap();
        std::fs::write(&file, b"{\"onboarding_do").unwrap();
        assert!(!carry_setup_to_mobile_in(&d, &s).unwrap(), "the backup says it is set up");
        // A view never set up gets the choices in its file, the text size too.
        std::fs::remove_file(d.join("launcher.json.bak")).unwrap();
        std::fs::remove_file(&file).unwrap();
        let big = crate::settings::Settings { text_size: crate::settings::TextSize::Large, ..s };
        assert!(carry_setup_to_mobile_in(&d, &big).unwrap());
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        assert_eq!((v["language"].as_str(), v["setup_carried"].as_bool()), (Some("de"), Some(true)));
        assert_eq!(v["text_size"], serde_json::to_value(crate::settings::TextSize::Large).unwrap());
    }
}
