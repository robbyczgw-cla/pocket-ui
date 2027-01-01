//! DS core choice and separate moments. Battery saves stay shared; moments do not.
use std::path::{Path, PathBuf};

pub const LEGACY_MARK_ENV: &str = "POCKET_DS_LEGACY_MARK";
pub const CORES: &[&str] = &["dsperate", "melondsds"];
pub fn label(core: &str) -> &'static str { if core == "dsperate" { "DSperate" } else { "melonDS" } }
pub const LEGACY_NOTE: &str = "Your earlier saved moments use melonDS. Choose melonDS in Runs on to load them. Your in-game save is shared.";

/// The DS core a game starts with when nobody chose one in Runs on. DSperate on the small chips (fast in software) and on the
/// handhelds whose GPU draws its 3D at 2x (`gpu_2x`: Options → Picture → Resolution, `render_scale`; the Snapdragon 865 and 8 Gen
/// 2 on Linux, full speed in Mario Kart DS's races at 2x and 3x, Retroid Mini V2 07.12.2026); melonDS DS elsewhere (Android, chips
/// not measured). A game with melonDS moments says where they are (`LEGACY_NOTE`).
pub fn default_for(weak_device: bool, gpu_2x: bool, android: bool) -> &'static str {
    if !android && (weak_device || gpu_2x) { "dsperate" } else { "melondsds" }
}

/// [`default_for`] on a Linux handheld of this model (the route and Runs on ask the same).
pub fn default_for_model(model: Option<crate::device::Model>) -> &'static str {
    let gpu_2x = crate::render_scale::class(model).and_then(|c| crate::render_scale::range(c, "nds")).is_some();
    default_for(model.is_some_and(small_chip), gpu_2x, false)
}

/// `Model::small_chip` lives with the Linux device code; Android's player builds this file without it (no small chips there).
fn small_chip(m: crate::device::Model) -> bool {
    #[cfg(target_os = "android")]
    { let _ = m; false }
    #[cfg(not(target_os = "android"))]
    { m.small_chip() }
}

/// The time of the newest moment under `base`: Continue's resume states (taken and retried ones too), the slots and Earlier.
fn newest_moment(base: &Path) -> Option<std::time::SystemTime> {
    let mut files = crate::slots::auto_candidates(&crate::slots::auto_path(base), true);
    files.extend((0..crate::slots::SLOTS).map(|s| crate::slots::state_path(base, s)));
    let saved = files.iter().filter_map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok());
    saved.chain(crate::timeline::entries(base).into_iter().map(|e| e.at)).max()
}

/// [`default_for_model`] for the game at `rom`. Where DSperate became the default because the GPU draws its 3D at 2x (the
/// Snapdragon handhelds, 0.9.1), a game whose newest moment is melonDS's keeps melonDS, so its Continue goes on as before,
/// until the player picks another emulator in Runs on (a choice always wins over this default). A game without moments, or
/// whose newest moment is DSperate's, gets DSperate. The small chips keep DSperate as before (melonDS is slow there; their
/// melonDS moments get `LEGACY_NOTE`).
pub fn default_for_game(model: Option<crate::device::Model>, rom: &Path) -> &'static str {
    default_for_bases(model, &crate::slots::base_at("nds", rom), &crate::slots::base_for_core_at("nds", rom, "dsperate"))
}

/// [`default_for_game`] with the game's moment folders: melonDS DS's (`melonds`, the system's own) and DSperate's.
pub fn default_for_bases(model: Option<crate::device::Model>, melonds: &Path, dsperate: &Path) -> &'static str {
    let default = default_for_model(model);
    if default != "dsperate" || model.is_some_and(small_chip) {
        return default;
    }
    match (newest_moment(melonds), newest_moment(dsperate)) {
        (Some(m), Some(d)) if m > d => "melondsds",
        (Some(_), None) => "melondsds",
        _ => default,
    }
}

pub fn default_core() -> &'static str {
    #[cfg(target_os = "android")]
    { default_for(false, false, true) }
    #[cfg(not(target_os = "android"))]
    { if cfg!(feature = "brick") { "dsperate" } else { default_for_model(crate::device::current().model) } }
}

/// Beside the release, so updating or rolling back also changes the core.
pub fn bundled_path() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default().join("cores/dsperate_libretro.so")
}

/// Old melonDS files stay byte-for-byte where they were. The DSperate directory
/// cannot collide with a ROM's stem, and works after Android's state-key resolver.
pub fn state_base(legacy: &Path, core: &str) -> PathBuf {
    if core != "dsperate" { return legacy.to_path_buf(); }
    legacy.parent().unwrap_or(Path::new("")).join(".cores/dsperate")
        .join(legacy.file_name().unwrap_or_default())
}

/// Recognize the bounded libretro state payload before another core sees it.
pub fn state_is_dsperate(data: &[u8]) -> bool {
    if data.get(4..8)!=Some(b"DSST") {return false;}
    let Some(size)=data.get(..4).and_then(|b| <[u8;4]>::try_from(b).ok()).map(u32::from_le_bytes) else {return false;};
    size>=8 && (size as usize).checked_add(4).is_some_and(|end| end<=data.len())
}

pub fn check_state(core_name: &str, data: &[u8]) -> Result<(), String> {
    match (core_name,state_is_dsperate(data)) {
        ("DSperate",false)=>Err("This is not a DSperate moment. Existing melonDS moments need melonDS in Runs on.".into()),
        (name,true) if name.starts_with("melonDS")=>Err("This moment needs DSperate in Runs on.".into()),
        _=>Ok(()),
    }
}

pub fn legacy_from_current(current: &Path, core: &str) -> Option<PathBuf> {
    if core!="dsperate" {return None;}
    let namespace=current.parent()?;
    if namespace.file_name()? != "dsperate" || namespace.parent()?.file_name()? != ".cores" {return None;}
    Some(namespace.parent()?.parent()?.join(current.file_name()?))
}

/// Preserve the older identity supplied by the launcher, never infer it from
/// a ROM which may already have been replaced. Existing marks are not changed.
pub fn retain_legacy_mark(current:&Path,core:&str,mark:&crate::frozen::Mark) {
    if mark.core!="melondsds"||mark.emulator!="pocket-core" {return;}
    let legacy=if core=="dsperate" {legacy_from_current(current,core)} else if core=="melondsds" {Some(current.to_path_buf())} else {None};
    let Some(legacy)=legacy else {return;};
    if crate::frozen_phone::read_mark(&legacy).is_none() && legacy_note(&legacy,"dsperate").is_some() {
        crate::frozen_phone::write_mark(&legacy,mark);
    }
}

fn legacy_note_marker(current: &Path) -> PathBuf {
    let mut p = current.as_os_str().to_owned();
    p.push(".legacy-note-seen");
    PathBuf::from(p)
}

fn system_time_nanos(t: std::time::SystemTime) -> u128 {
    t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
}

fn read_seen_marker(marker: &Path) -> Option<u128> {
    let text = std::fs::read_to_string(marker).ok()?;
    if let Ok(nanos) = text.trim().parse::<u128>() {
        return Some(nanos);
    }
    std::fs::metadata(marker).ok()?.modified().ok().map(system_time_nanos)
}

fn newest_legacy_moment(legacy: &Path) -> Option<std::time::SystemTime> {
    let mut files = crate::slots::auto_candidates(&crate::slots::auto_path(legacy), false);
    files.extend((0..crate::slots::SLOTS).map(|s| crate::slots::state_path(legacy, s)));
    let saved = files.into_iter().filter_map(|p| {
        let m = std::fs::metadata(&p).ok()?;
        m.is_file().then(|| m.modified().unwrap_or(std::time::UNIX_EPOCH))
    });
    saved.chain(crate::timeline::entries(legacy).into_iter().map(|e| e.at)).max()
}

/// Shows [`LEGACY_NOTE`] once when DSperate starts beside existing melonDS moments, recording the newest melonDS
/// moment timestamp in a marker beside `current`. Subsequent DSperate starts stay quiet until a newer melonDS
/// moment is saved.
pub fn note_for_current(current: &Path, core: &str) -> Option<&'static str> {
    let legacy = legacy_from_current(current, core)?;
    let latest = newest_legacy_moment(&legacy)?;
    let latest_nanos = system_time_nanos(latest);
    let marker = legacy_note_marker(current);
    if read_seen_marker(&marker).is_some_and(|seen| latest_nanos <= seen) {
        return None;
    }
    let _ = crate::fsutil::replace_file(&marker, format!("{latest_nanos}\n").as_bytes());
    Some(LEGACY_NOTE)
}

pub fn legacy_note(legacy: &Path, core: &str) -> Option<&'static str> {
    if core != "dsperate" { return None; }
    newest_legacy_moment(legacy).map(|_| LEGACY_NOTE)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn small_chips_and_the_2x_handhelds_start_dsperate_android_and_the_rest_melonds() {
        assert_eq!(default_for(true, false, false), "dsperate");
        assert_eq!(default_for(false, true, false), "dsperate", "the GPU draws its 3D at 2x");
        for args in [(false, false, false), (false, false, true), (true, false, true), (false, true, true)] {
            assert_eq!(default_for(args.0, args.1, args.2), "melondsds", "{args:?}");
        }
        use crate::device::{Model, H700_BOARDS};
        // Retroid Mini V2 and the Snapdragon 8 Gen 2 handhelds: DSperate at 2x; an H700: DSperate (software); the RG556 (T820,
        // not measured) and an unknown handheld keep melonDS.
        for m in [Model::MiniV2, Model::Pocket5, Model::Odin2, Model::H700(&H700_BOARDS[0])] {
            assert_eq!(default_for_model(Some(m)), "dsperate", "{m:?}");
        }
        for m in [Some(Model::Rg556), Some(Model::RgRotate), None] {
            assert_eq!(default_for_model(m), "melondsds", "{m:?}");
        }
    }
    /// The 0.9.1 switch to DSperate on the Snapdragon handhelds never breaks a Continue: a game whose newest moment is
    /// melonDS's stays on melonDS DS (its Continue loads that moment from melonDS DS's own folder), a fresh game and one
    /// whose newest moment is DSperate's get DSperate; the small chips keep DSperate as before.
    #[test]
    fn a_game_whose_newest_moment_is_melonds_s_stays_on_melonds() {
        use crate::device::{Model, H700_BOARDS};
        use std::time::{Duration, SystemTime};
        let d = crate::testutil::TestDir::new("ds-default-for-game");
        let melonds = d.join("Mario Kart DS");
        let dsperate = state_base(&melonds, "dsperate");
        std::fs::create_dir_all(dsperate.parent().unwrap()).unwrap();
        let at = |p: &Path, secs_ago: u64| {
            let f = std::fs::File::create(p).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(secs_ago)).unwrap();
        };
        let mini = Some(Model::MiniV2);
        assert_eq!(default_for_bases(mini, &melonds, &dsperate), "dsperate", "a fresh game: DSperate at 2x");
        // melonDS DS's resume state from before the update: the game stays there, and that is where Continue looks.
        let auto = crate::slots::auto_path(&melonds);
        at(&auto, 3600);
        assert_eq!(default_for_bases(mini, &melonds, &dsperate), "melondsds");
        assert_eq!(crate::slots::for_core_path_check(&melonds, "melondsds"), melonds, "melonDS DS's moments are the game's own folder");
        assert_eq!(default_for_bases(Some(Model::Odin2), &melonds, &dsperate), "melondsds", "the 8 Gen 2 too");
        assert_eq!(default_for_bases(Some(Model::H700(&H700_BOARDS[0])), &melonds, &dsperate), "dsperate", "the small chips as before");
        // Played in DSperate since (the player picked it once): its newer moment decides.
        at(&crate::slots::state_path(&dsperate, 0), 60);
        assert_eq!(default_for_bases(mini, &melonds, &dsperate), "dsperate");
        // A newer melonDS moment again (here a slot; Continue's resume states and Earlier count the same).
        at(&crate::slots::state_path(&melonds, 2), 10);
        assert_eq!(default_for_bases(mini, &melonds, &dsperate), "melondsds");
    }

    #[test]
    fn foreign_or_truncated_moments_are_refused_before_the_core_is_called() {
        let mut state=8u32.to_le_bytes().to_vec();state.extend_from_slice(b"DSST\x01\0\0\0");
        assert!(state_is_dsperate(&state));
        assert!(check_state("DSperate",&state).is_ok());
        assert!(check_state("melonDS DS",&state).unwrap_err().contains("DSperate"));
        assert!(check_state("DSperate",b"legacy melonDS state").unwrap_err().contains("melonDS"));
        assert!(!state_is_dsperate(&state[..state.len()-1]));
        state[..4].copy_from_slice(&u32::MAX.to_le_bytes());assert!(!state_is_dsperate(&state));
        assert!(check_state("mGBA",b"unrelated").is_ok());
    }

    #[test]
    fn switching_cores_keeps_all_existing_moments_and_the_shared_save() {
        let d=crate::testutil::TestDir::new("ds-core-moments");
        let old=d.join("nds/Game");std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        let auto=crate::slots::auto_path(&old);let slot=crate::slots::state_path(&old,0);
        std::fs::write(&auto,b"old melonDS auto").unwrap();
        std::fs::write(&slot,b"old melonDS slot").unwrap();
        let save=d.join("Game.sav");std::fs::write(&save,b"shared battery").unwrap();
        let new=state_base(&old,"dsperate");std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(crate::slots::auto_path(&new),b"DSperate auto").unwrap();
        std::fs::write(crate::slots::state_path(&new,0),b"DSperate slot").unwrap();
        assert_eq!(std::fs::read(&auto).unwrap(),b"old melonDS auto");
        assert_eq!(std::fs::read(&slot).unwrap(),b"old melonDS slot");
        assert_eq!(std::fs::read(&save).unwrap(),b"shared battery");
        assert_eq!(state_base(&old,"melondsds"),old);
        assert_eq!(legacy_note(&old,"dsperate"),Some(LEGACY_NOTE));
        assert_eq!(legacy_from_current(&new,"dsperate"),Some(old.clone()));
        assert_eq!(note_for_current(&new,"dsperate"),Some(LEGACY_NOTE));
        assert_eq!(legacy_note(&old,"melondsds"),None);
    }

    #[test]
    fn continue_and_earlier_survive_switching_back_without_trusting_a_replaced_rom() {
        const CHILD: &str = "POCKET_DS_SAVE_TEST";
        let Ok(root) = std::env::var(CHILD) else {
            let d=crate::testutil::TestDir::new("ds-continue");
            let status=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","ds::tests::continue_and_earlier_survive_switching_back_without_trusting_a_replaced_rom","--nocapture"])
                .env(CHILD,d.as_os_str()).env("POCKETUI_STATES",d.join("states")).status().unwrap();
            assert!(status.success());return;
        };
        let rom=Path::new(&root).join("Game.nds");std::fs::write(&rom,b"owned test game identity").unwrap();
        let old=crate::slots::base_for_core("nds","Game","melondsds");
        let new=crate::slots::base_for_core("nds","Game","dsperate");
        crate::state_file::lay_out(&crate::slots::auto_path(&old),b"legacy moment").unwrap();
        let old_mark=crate::frozen::Mark::new("pocket-core","melondsds",&rom,None).unwrap();
        retain_legacy_mark(&new,"dsperate",&old_mark);
        crate::state_file::lay_out(&crate::slots::auto_path(&new),b"new moment").unwrap();
        let new_mark=crate::frozen::Mark::new("pocket-core","dsperate",&rom,None).unwrap();
        crate::frozen_phone::write_mark(&new,&new_mark);
        let earlier=crate::timeline::Name::parse("earlier1").unwrap();
        crate::state_file::lay_out(&crate::timeline::path(&old,earlier),b"old earlier").unwrap();
        crate::state_file::lay_out(&crate::timeline::path(&new,earlier),b"new earlier").unwrap();
        for (core,last_mark,base,expected) in [
            ("dsperate",old_mark,&new,&b"new earlier"[..]),
            ("melondsds",new_mark,&old,&b"old earlier"[..]),
        ] {
            let game=crate::frozen::Game {system:"nds".into(),path:rom.clone(),emulator:"pocket-core".into(),core:core.into(),mark:Some(last_mark),patches:Vec::new()};
            let files=crate::frozen::resume_files(&game);
            assert!(crate::frozen::is_frozen(&game,&files),"Continue with {core}");
            assert_eq!(crate::timeline::entries(base).len(),1);
            assert_eq!(crate::state_file::read(&crate::timeline::path(base,earlier)).unwrap(),expected);
            std::fs::write(&rom,b"a different replacement ROM").unwrap();
            assert!(!crate::frozen::is_frozen(&game,&files),"{core}: don't resume another ROM's moment");
            std::fs::write(&rom,b"owned test game identity").unwrap();
        }
        assert_eq!(crate::state_file::read(&crate::slots::auto_path(&old)).unwrap(),b"legacy moment");
    }

    #[test]
    fn legacy_note_shows_once_and_reappears_only_after_a_newer_melonds_moment() {
        use std::time::{Duration, SystemTime};
        let d = crate::testutil::TestDir::new("ds-legacy-note-once");
        let legacy = d.join("nds/Chrono Trigger");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        let current = state_base(&legacy, "dsperate");
        let at = |p: &Path, secs: u64| {
            std::fs::write(p, b"moment").unwrap();
            std::fs::File::options().write(true).open(p).unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
        };

        // No melonDS moments yet: quiet and no marker written.
        assert_eq!(note_for_current(&current, "dsperate"), None);
        assert!(!legacy_note_marker(&current).exists());

        // First DSperate start with an older melonDS moment: shows once and writes the marker.
        let legacy_auto = crate::slots::auto_path(&legacy);
        at(&legacy_auto, 1_700_000_000);
        assert_eq!(note_for_current(&current, "dsperate"), Some(LEGACY_NOTE));
        assert!(legacy_note_marker(&current).is_file());

        // Subsequent DSperate starts stay quiet (even across both Linux and Android-style paths).
        assert_eq!(note_for_current(&current, "dsperate"), None);
        assert_eq!(note_for_current(&current, "dsperate"), None);
        // Switching back to melonDS never shows the DSperate legacy note.
        assert_eq!(note_for_current(&legacy, "melondsds"), None);

        // Saving a newer melonDS moment (e.g. a slot) triggers the note once on the next DSperate return.
        let legacy_slot = crate::slots::state_path(&legacy, 1);
        at(&legacy_slot, 1_700_000_120);
        assert_eq!(note_for_current(&current, "dsperate"), Some(LEGACY_NOTE));
        assert_eq!(note_for_current(&current, "dsperate"), None);

        // A newer Earlier moment in melonDS also re-arms the one-shot note.
        let earlier = crate::timeline::Name::parse("earlier1").unwrap();
        at(&crate::timeline::path(&legacy, earlier), 1_700_000_240);
        assert_eq!(note_for_current(&current, "dsperate"), Some(LEGACY_NOTE));
        assert_eq!(note_for_current(&current, "dsperate"), None);

        // Android key-based state layout uses the exact same function and marker rule.
        let android_legacy = crate::frozen_phone::base(&d, "00c0ffee12345678", "Chrono Trigger.nds");
        std::fs::create_dir_all(android_legacy.parent().unwrap()).unwrap();
        let android_current = state_base(&android_legacy, "dsperate");
        at(&crate::slots::auto_path(&android_legacy), 1_700_000_050);
        assert_eq!(note_for_current(&android_current, "dsperate"), Some(LEGACY_NOTE));
        assert_eq!(note_for_current(&android_current, "dsperate"), None);
    }
}
