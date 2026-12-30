//! Settings > On start: what pocket-ui opens when the Pocket starts, Home (the default) or the game played last,
//! like a console woken from standby. Before dispatch, `guarded_start` protects both launch paths. In `decide`, every
//! rule is a test:
//!
//! 1. The resume note of a power off or a battery that ran out while asleep (`sleep::take_resume`) always wins, as
//!    before this setting existed, whatever it says.
//! 2. "Home" is Home.
//! 3. Only the first start of pocket-ui in a boot continues a game. A start after that is the launcher bringing it back
//!    after a crash, an update or a deploy, or EmulationStation handing back: Home. The boot is told by the kernel's
//!    boot id, kept in `<data>/started-boot` (`first_start_this_boot`).
//! 4. A crash notice waiting (pocket-ui panicked, or the last boot ended without a clean shutdown, `crash.rs`): Home.
//!    A game that froze the device must not be started straight into again.
//! 5. The last game must have ended well. `<data>/last-game.json` says which game was started last and how it ended
//!    (`note_started`, `note_ended`): still "playing" (pocket-ui or the device went down under it) or "failed" (the
//!    emulator ended with an error nobody asked for, the case that also sends a pocket-core game to RetroArch,
//!    `fallback.rs`) means Home. So does a record of a different game than the one to continue, or none at all.
//! 6. The game to continue is the first recent game Home shows (it still exists, its system isn't hidden).

use std::path::{Path, PathBuf};

/// Settings > On start.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnStart {
    #[default]
    Home,
    /// The game played last, from where it was left.
    Continue,
}

impl OnStart {
    /// The value on the Settings row.
    pub fn label(self) -> &'static str {
        match self {
            OnStart::Home => "Home",
            OnStart::Continue => "Last game",
        }
    }

    pub fn toggled(self) -> OnStart {
        match self {
            OnStart::Home => OnStart::Continue,
            OnStart::Continue => OnStart::Home,
        }
    }
}

/// How the game started last ended, as far as pocket-ui saw it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ended {
    /// Started and not seen ending: pocket-ui or the device went down while it ran.
    Playing,
    /// Ended normally (Quit, the emulator's own exit, a save and quit before sleep or power off).
    Ok,
    /// Ended with an error nobody asked for.
    Failed,
}

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub struct LastGame {
    pub path: PathBuf,
    pub ended: Ended,
    #[serde(default)]
    app_version: Option<String>,
    /// Set before dispatch, replaced by Playing as soon as the launch worker takes over.
    #[serde(default)]
    pending: bool,
    /// With `pending`: there was no note before, so none is left when that start comes to nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    first: bool,
}

impl LastGame {
    pub(crate) fn new(path: &Path, ended: Ended) -> Self {
        Self { path: path.into(), ended, app_version: Some(crate::update::app_version().into()), pending: false, first: false }
    }
}

const LAST_GAME_FILE: &str = "last-game.json";
const BOOT_FILE: &str = "started-boot";

/// Notes that the game `path` is being started, right before its process is. An atomic replacement, without waiting for the
/// card: a note lost to a power cut leaves an older one, and a power cut leaves a crash notice that sends the start to Home
/// anyway (rule 4). A start that gets no process after all gives the note back ([`StartNote::take_back`]).
pub fn note_started(data_dir: &Path, path: &Path) -> std::io::Result<StartNote> {
    let before = last_game(data_dir);
    replace(data_dir, &LastGame::new(path, Ended::Playing))?;
    Ok(StartNote { path: path.into(), before })
}

/// What the note said before a start put its own there.
#[derive(Debug)]
pub struct StartNote {
    path: PathBuf,
    before: Option<LastGame>,
}

impl StartNote {
    /// The start came to nothing: the note says again how the game before ended. One that isn't this start's any more stays.
    pub fn take_back(self, data_dir: &Path) -> std::io::Result<()> {
        if last_game(data_dir).is_some_and(|l| l.path == self.path && l.ended == Ended::Playing && !l.pending) {
            before_the_start(data_dir, self.before)?;
        }
        Ok(())
    }
}

/// A start the Pocket made by itself was refused before it got its own note: that was no interruption ([`guarded_start`]).
pub fn start_refused(data_dir: &Path) -> std::io::Result<()> {
    match last_game(data_dir) {
        Some(l) if l.pending => before_the_start(data_dir, Some(l)),
        _ => Ok(()),
    }
}

fn before_the_start(data_dir: &Path, before: Option<LastGame>) -> std::io::Result<()> {
    match before.filter(|l| !l.first) {
        Some(l) => replace(data_dir, &LastGame { pending: false, ..l }),
        None => match std::fs::remove_file(data_dir.join(LAST_GAME_FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

/// Whether a game's end counts as failed: it ended with an error and nobody asked it to quit. A standalone emulator
/// that pocket-ui closed after Quit often ends "with an error": ARMSX2 (PCSX2's Qt host) ends on the Quit plan's second
/// SIGTERM with `quick_exit(1)`, after the resume state and the memory cards are written, and on the RG556 it first
/// shows two "Error" dialogs about its render window (01.12.2026). runemu.sh then logs "exiting with 1"; that is no
/// failed game.
pub fn ended_failed(exit_ok: bool, quit_requested: bool) -> bool {
    !exit_ok && !quit_requested
}

/// Notes how the game `path` ended. `failed`: it ended with an error and nobody asked it to quit (`ended_failed`).
pub fn note_ended(data_dir: &Path, path: &Path, failed: bool) {
    write(data_dir, &LastGame::new(path, if failed { Ended::Failed } else { Ended::Ok }));
}

fn write(data_dir: &Path, last: &LastGame) {
    let _ = replace(data_dir, last);
}

fn replace(data_dir: &Path, last: &LastGame) -> std::io::Result<()> {
    crate::fsutil::replace_file(&data_dir.join(LAST_GAME_FILE), &serde_json::to_vec(last).map_err(std::io::Error::other)?)
}

/// The game started last and how it ended; None when nothing was noted or the note can't be read.
pub fn last_game(data_dir: &Path) -> Option<LastGame> {
    serde_json::from_slice(&std::fs::read(data_dir.join(LAST_GAME_FILE)).ok()?).ok()
}

/// Whether this is pocket-ui's first start in the boot `boot_id`, and notes that it has started in it. Without a boot
/// id (not Linux) every start counts as the first.
pub fn first_start_this_boot(data_dir: &Path, boot_id: Option<&str>) -> bool {
    let Some(id) = boot_id else { return true };
    let file = data_dir.join(BOOT_FILE);
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    if before.trim() == id {
        return false;
    }
    let _ = std::fs::write(&file, id);
    true
}

/// What the start found.
pub struct Facts<'a> {
    pub setting: OnStart,
    /// A power off or a sleep that ran out of battery left a resume note (`sleep::take_resume`).
    pub resume_note: Option<&'a Path>,
    /// The first-start setup is done (it runs instead of Home otherwise).
    pub onboarded: bool,
    /// See `first_start_this_boot`.
    pub first_start_this_boot: bool,
    /// A crash or unclean shutdown notice is waiting to be shown.
    pub crash_notice: bool,
    pub last_game: Option<&'a LastGame>,
    /// The first recent game Home shows.
    pub recent: Option<&'a Path>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    /// Open the game of the resume note.
    Resume,
    /// Open the most recent game.
    Continue,
    /// Stay on Home, and why (for the log).
    Home(&'static str),
}

#[cfg(target_os = "linux")]
fn back_key(layout: crate::button_layout::ButtonLayout) -> evdev::KeyCode {
    if layout.is_printed_a(crate::pad::Button::South) { evdev::KeyCode::BTN_EAST } else { evdev::KeyCode::BTN_SOUTH }
}

/// EVIOCGKEY includes presses that predate the input thread. Consult the current menu layout.
#[cfg(target_os = "linux")]
pub fn back_held() -> bool {
    let key = back_key(crate::button_layout::get());
    evdev::enumerate().any(|(_, device)| {
        crate::pad::linux::is_wanted(&device)
            && device.get_key_state().is_ok_and(|keys| keys.contains(key))
    })
}

fn persist(data: &Path, last: &LastGame) -> std::io::Result<()> {
    let json = serde_json::to_vec(last).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(&data.join(LAST_GAME_FILE), &json)
}

/// The normal Playing marker is written late in preparation. Cover the gap before it,
/// including a crash as soon as the UI dispatches the game. Keep the previous outcome
/// so a skipped boot can acknowledge the interruption without blessing a failed game.
pub fn guarded_start(data: &Path, facts: &Facts, held: impl FnOnce() -> bool) -> Decision {
    if let Some(last) = facts.last_game {
        let version = crate::update::app_version();
        let changed = last.app_version.as_deref().is_some_and(|v| v != version);
        if last.pending || changed {
            let acknowledged = LastGame::new(&last.path, last.ended);
            let _ = persist(data, &acknowledged);
            return Decision::Home(if changed { "version changed" } else { "automatic launch interrupted" });
        }
    }
    let choice = decide(facts);
    let path = match choice {
        Decision::Resume => facts.resume_note,
        Decision::Continue => facts.recent,
        Decision::Home(_) => return choice,
    };
    if held() {
        return Decision::Home("B held at start");
    }
    let Some(path) = path else { return Decision::Home("no game to launch") };
    let mut marker = facts.last_game.cloned().unwrap_or_else(|| LastGame { first: true, ..LastGame::new(path, Ended::Playing) });
    marker.pending = true;
    marker.app_version = Some(crate::update::app_version().into());
    if persist(data, &marker).is_err() {
        return Decision::Home("cannot protect automatic launch");
    }
    choice
}

pub fn decide(f: &Facts) -> Decision {
    if f.resume_note.is_some() {
        return Decision::Resume;
    }
    if f.setting == OnStart::Home {
        return Decision::Home("On start is Home");
    }
    if !f.onboarded {
        return Decision::Home("the first-start setup runs");
    }
    if !f.first_start_this_boot {
        return Decision::Home("pocket-ui was started before in this boot (a crash, an update or a restart)");
    }
    if f.crash_notice {
        return Decision::Home("the last run ended in a crash or without a clean shutdown");
    }
    let Some(recent) = f.recent else { return Decision::Home("no recent game") };
    match f.last_game {
        Some(l) if l.path == recent && l.ended == Ended::Ok => Decision::Continue,
        Some(l) if l.path == recent && l.ended == Ended::Failed => Decision::Home("the last game ended with an error"),
        Some(l) if l.path == recent => Decision::Home("the last game was still running when pocket-ui ended"),
        Some(_) => Decision::Home("the last game started is not the last one played"),
        None => Decision::Home("no record of how the last game ended"),
    }
}

#[cfg(test)]
mod tests {
    /// RG556 30.11./01.12.2026: every Save & quit of ARMSX2 ended with runemu "exiting with 1" (its second SIGTERM);
    /// a Quit pocket-ui asked for is never a failed game, whatever the exit status. An error nobody asked for is.
    #[test]
    fn an_exit_error_after_quit_is_no_failed_game() {
        assert!(!super::ended_failed(false, true), "ARMSX2 closed by Quit with exit 1");
        assert!(!super::ended_failed(true, false));
        assert!(super::ended_failed(false, false), "a crash nobody asked for");
    }

    use super::*;
    use crate::testutil::TestDir;

    fn dir(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("onstart-{name}"))
    }

    const ROM: &str = "/storage/roms/gbc/uCity.gbc";

    fn ended(ended: Ended) -> LastGame {
        LastGame::new(Path::new(ROM), ended)
    }

    /// Everything in favour of continuing; each test changes one thing.
    fn facts(last: &LastGame) -> Facts<'_> {
        Facts {
            setting: OnStart::Continue,
            resume_note: None,
            onboarded: true,
            first_start_this_boot: true,
            crash_notice: false,
            last_game: Some(last),
            recent: Some(Path::new(ROM)),
        }
    }

    #[test]
    fn continues_the_last_game_on_the_first_start_after_a_clean_end() {
        let ok = ended(Ended::Ok);
        assert_eq!(decide(&facts(&ok)), Decision::Continue);
    }

    #[test]
    fn home_is_the_default_and_stays_home() {
        assert_eq!(OnStart::default(), OnStart::Home);
        let ok = ended(Ended::Ok);
        let f = Facts { setting: OnStart::Home, ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)));
    }

    #[test]
    fn the_resume_note_of_a_power_off_wins_whatever_the_setting_and_the_crash_signs() {
        let playing = ended(Ended::Playing);
        for setting in [OnStart::Home, OnStart::Continue] {
            let f = Facts { setting, resume_note: Some(Path::new(ROM)), first_start_this_boot: false, crash_notice: true, recent: None, last_game: Some(&playing), ..facts(&playing) };
            assert_eq!(decide(&f), Decision::Resume);
        }
    }

    #[test]
    fn a_restart_in_the_same_boot_goes_home() {
        // The launcher brought pocket-ui back after a crash or an update, or it was deployed again.
        let ok = ended(Ended::Ok);
        let f = Facts { first_start_this_boot: false, ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)));
    }

    #[test]
    fn a_crash_notice_goes_home() {
        let ok = ended(Ended::Ok);
        let f = Facts { crash_notice: true, ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)));
    }

    #[test]
    fn a_game_that_failed_or_never_ended_is_not_started_again() {
        for e in [Ended::Failed, Ended::Playing] {
            let last = ended(e);
            assert!(matches!(decide(&facts(&last)), Decision::Home(_)), "{e:?}");
        }
    }

    #[test]
    fn without_a_matching_clean_record_it_stays_home() {
        let ok = ended(Ended::Ok);
        let f = Facts { last_game: None, ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)), "no record");
        let other = LastGame::new(Path::new("/storage/roms/gba/other.gba"), Ended::Ok);
        let f = Facts { last_game: Some(&other), ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)), "a record of another game");
        let f = Facts { recent: None, ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)), "nothing played");
        let f = Facts { onboarded: false, ..facts(&ok) };
        assert!(matches!(decide(&f), Decision::Home(_)), "setup");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn guarded_start_uses_the_back_button_in_either_layout() {
        use crate::button_layout::ButtonLayout;
        assert_eq!(back_key(ButtonLayout::Nintendo), evdev::KeyCode::BTN_SOUTH);
        assert_eq!(back_key(ButtonLayout::Xbox), evdev::KeyCode::BTN_EAST);
    }

    fn boot(d: &Path, resume: bool, held: bool) -> Decision {
        let last = last_game(d).unwrap();
        let f = Facts { resume_note: resume.then_some(Path::new(ROM)), ..facts(&last) };
        guarded_start(d, &f, || held)
    }

    #[test]
    fn guarded_start_honours_b_even_on_a_legacy_record() {
        for (resume, launch) in [(false, Decision::Continue), (true, Decision::Resume)] {
            let d = dir("held");
            std::fs::write(d.join(LAST_GAME_FILE), format!(r#"{{"path":"{ROM}","ended":"ok"}}"#)).unwrap();
            assert!(matches!(boot(&d, resume, true), Decision::Home(_)));
            assert_eq!(boot(&d, resume, false), launch, "holding B did not change the setting");
        }
    }

    #[test]
    fn guarded_start_acknowledges_an_offline_update_once() {
        for (resume, launch) in [(false, Decision::Continue), (true, Decision::Resume)] {
            let d = dir("version");
            let mut older = ended(Ended::Ok);
            older.app_version = Some("previous".into());
            write(&d, &older);
            assert!(matches!(boot(&d, resume, false), Decision::Home(_)));
            assert_eq!(boot(&d, resume, false), launch);
        }
    }

    #[test]
    fn guarded_start_covers_both_paths_before_the_worker() {
        for (resume, launch) in [(false, Decision::Continue), (true, Decision::Resume)] {
            let d = dir("dispatch");
            let path = Path::new(ROM);
            note_ended(&d, path, false);
            assert_eq!(boot(&d, resume, false), launch);
            assert!(matches!(boot(&d, resume, false), Decision::Home(_)), "crash before note_started");
            assert_eq!(boot(&d, resume, false), launch, "the interruption was acknowledged");
            note_started(&d, path).unwrap();
            assert!(matches!(boot(&d, false, false), Decision::Home(_)), "still playing");
            note_ended(&d, path, false);
            assert_eq!(boot(&d, resume, false), launch, "normal handoff clears the marker");
        }
    }

    #[test]
    fn guarded_start_requires_a_writable_marker() {
        let d = dir("blocked");
        let ok = ended(Ended::Ok);
        std::fs::create_dir(d.join(LAST_GAME_FILE)).unwrap();
        assert!(matches!(guarded_start(&d, &facts(&ok), || false), Decision::Home(_)));
    }

    #[test]
    fn the_record_follows_start_and_end() {
        let d = dir("record");
        assert_eq!(last_game(&d), None);
        note_started(&d, Path::new(ROM)).unwrap();
        assert_eq!(last_game(&d), Some(ended(Ended::Playing)));
        note_ended(&d, Path::new(ROM), false);
        assert_eq!(last_game(&d), Some(ended(Ended::Ok)));
        note_ended(&d, Path::new(ROM), true);
        assert_eq!(last_game(&d), Some(ended(Ended::Failed)));
        // pocket-core failed to start it, RetroArch takes over (`fallback`): playing again, then its own end counts.
        note_started(&d, Path::new(ROM)).unwrap();
        note_ended(&d, Path::new(ROM), false);
        assert_eq!(last_game(&d), Some(ended(Ended::Ok)));
        std::fs::write(d.join(LAST_GAME_FILE), b"{garbage").unwrap();
        assert_eq!(last_game(&d), None);
    }

    /// A start that got no process: the next start of the Pocket decides as if A had never been pressed, whatever the note
    /// said before, with one of its own or refused before it. A power cut under a running game still goes Home.
    #[test]
    fn a_refused_start_leaves_the_next_decision_as_it_was() {
        let other = Path::new("/storage/roms/gba/other.gba");
        let next = |d: &Path| {
            let last = last_game(d);
            let ok = ended(Ended::Ok);
            decide(&Facts { last_game: last.as_ref(), ..facts(&ok) })
        };
        for before in [Some(ended(Ended::Ok)), Some(ended(Ended::Failed)), Some(ended(Ended::Playing)), None] {
            let d = dir("refused");
            if let Some(b) = &before { write(&d, b); }
            let decided = next(&d);
            note_started(&d, other).unwrap().take_back(&d).unwrap();
            assert_eq!((last_game(&d), next(&d)), (before.clone(), decided), "{before:?}");
            // Started by the Pocket itself, refused before and after its own note.
            for noted in [false, true] {
                let clean = ended(Ended::Ok);
                let resume = Facts { resume_note: Some(Path::new(ROM)), last_game: before.as_ref(), ..facts(before.as_ref().unwrap_or(&clean)) };
                assert_eq!(guarded_start(&d, &resume, || false), Decision::Resume);
                if noted { note_started(&d, Path::new(ROM)).unwrap().take_back(&d).unwrap(); } else { start_refused(&d).unwrap(); }
                assert_eq!((last_game(&d), next(&d)), (before.clone(), decided), "{before:?}, noted {noted}");
            }
        }
        let d = dir("refused-late");
        note_ended(&d, Path::new(ROM), false);
        let first = note_started(&d, other).unwrap();
        let _second = note_started(&d, Path::new(ROM)).unwrap();
        first.take_back(&d).unwrap();
        assert_eq!(last_game(&d), Some(ended(Ended::Playing)), "another start's note stays");
        assert!(matches!(next(&d), Decision::Home(_)));
    }

    #[test]
    fn only_the_first_start_of_a_boot_counts_as_first() {
        let d = dir("boot");
        assert!(first_start_this_boot(&d, Some("boot-a")));
        assert!(!first_start_this_boot(&d, Some("boot-a")), "restarted in the same boot");
        assert!(!first_start_this_boot(&d, Some("boot-a")));
        assert!(first_start_this_boot(&d, Some("boot-b")), "a new boot");
        assert!(first_start_this_boot(&d, None), "no boot id: always the first");
    }

    #[test]
    fn the_setting_reads_and_writes_as_words() {
        assert_eq!(serde_json::to_string(&OnStart::Continue).unwrap(), "\"continue\"");
        assert_eq!(serde_json::from_str::<OnStart>("\"home\"").unwrap(), OnStart::Home);
        assert_eq!(OnStart::Home.toggled(), OnStart::Continue);
        assert_eq!(OnStart::Continue.toggled().label(), "Home");
    }
}
