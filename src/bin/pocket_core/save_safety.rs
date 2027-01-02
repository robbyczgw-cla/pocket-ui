//! Save failures against a real stub core, without a compositor, audio or player files.
use super::*;
use std::process::Command;

pub(super) fn app(root: &Path) -> App {
    let core = Core::load(&root.join("stub.so"), &root.join("Game.gb"), root, root, &[]).unwrap();
    let input = Arc::new(Inputs::new(Vec::new(), None));
    let touch = Arc::new(pocket_ui::touch::Shared::default());
    let (_, commands) = std::sync::mpsc::channel();
    let session = pocket_ui::moments::open(&root.join("Game"), root, pocket_ui::moments::Rotates::Yes).begin(pocket_ui::moments::PREV_WAIT);
    let ex = Extras::new(&Default::default(), Power::with_root(root, root.join("restore.json")));
    App {
        status: pocket_ui::core_status::Publisher::new(root.join("pocket-core.status")),
        core,
        window: None,
        gfx: None, soft: None, #[cfg(feature = "brick")] brick_gles: None, #[cfg(feature = "brick")] brick_picture: BrickPicture::default(),
        audio: None,
        audio_opening: None,
        shown_at: None,
        quiet_picture: false,
        input,
        touch,
        mapping: Mapping::defaults("gb"),
        stick_pad: Default::default(),
        exit_since: None,
        frames: 0,
        stats: Stats { emulated: 0, started: Instant::now(), last_swap: None, intervals: Vec::new(), run_ms: Vec::new(), draw_ms: Vec::new(), strip_us: Vec::new() },
        bench: None,
        period: Duration::from_micros(16_667),
        pacer: pocket_ui::core_pacing::Pacer::new(60.0, 60.0),
        refresh_tracker: pocket_ui::core_pacing::RefreshTracker::new(60.0),
        pacing: Default::default(),
        pacing_at: Instant::now(),
        last_frame: None,
        rendered: false,
        album: None,
        album_ring: std::collections::VecDeque::new(),
        album_moment: false,
        states: root.join("Game"),
        active_patches: Vec::new(),
        commands,
        video: VideoSettings::default(),
        slot: 0,
        video_src: ("gb".into(), root.join("Game.gb")),
        paused: false,
        sleeping: false,
        dark: false,
        hold: false,
        hold_still: false,
        hold_pause: false,
        fade_in: Default::default(),
        hold_down: None,
        crt_on: false,
        crt_started: false,
        crt_screen: pocket_ui::crt_on::Screen::Tv,
        boot_wait: None,
        boot_wait_buf: Vec::new(),
        woke_frame: false,
        card_said: false,
        held_mask: [0; players::MAX],
        ds_pad: Default::default(),
        toggled: Default::default(),
        view: (0, 0),
        early: None,
        ex,
        hud: Hud::default(),
        nominal_samples: 1600,
        audio_peak: 0,
        rotate_override: None,
        inject_release: Vec::new(),
        resume_in: None,
        moment_due: false,
        fresh: None,
        stayed: None,
        cheevos: None,
        hardcore: false,
        pause_wait: false,
        chime: Default::default(),
        shots: None,
        state_writer: pocket_ui::state_writer::StateWriter::start_noting(session.captures()),
        slot_failed: Vec::new(),
        undo_mem: None,
        loaded_with_undo: false,
        chime_gain: 0.0,
        pixel_window: Default::default(),
        pixel_live: Default::default(),
        discs: None,
        timeline: Default::default(),
        paused_at: None,
        freeze: Default::default(),
        session,
        headphones_disconnected: Arc::new(AtomicBool::new(false)),
        _disconnect_watch: None,
        profile_summary: None,
        #[cfg(feature = "brick")]
        panel_refresh: None,
    }
}

/// An order as pocket-ui sends it, with a number of its own.
pub(super) fn order(kind: Quit) -> Order {
    Order { kind, token: Some(exit_receipt::new_token()) }
}

/// Sends the order through `end_session`: whether the game ends, and what its receipt says to this order.
pub(super) fn ends(app: &mut App, kind: Quit) -> (bool, exit_receipt::Receipt) {
    let order = order(kind);
    let ends = app.end_session(order);
    let receipt = exit_receipt::read_exit(&exit_receipt::file(), exit_receipt::own_pgid(), order.token.unwrap()).unwrap_or_else(|| panic!("{kind:?}: no receipt"));
    assert_eq!(receipt.alive, !ends, "{kind:?}: {receipt:?}");
    (ends, receipt)
}

pub(super) fn child(name: &str, test: impl FnOnce(&Path)) {
    if let Some(root) = std::env::var_os("POCKET_SAVE_SAFETY_CHILD") {
        test(Path::new(&root));
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let source = include_str!("../../../tests/common/blocked_serialize.c").replace("#include \"POCKET_SHARED_STUB\"", include_str!("../../../scripts/crash-sweep/stub-core.c")).replace(
        "memset(d, marker, s); return true;", "if (getenv(\"POCKET_SAVE_REFUSE\")) return false; memset(d, marker, s); return true;");
    let source = if name.contains("double_refusal") || name.contains("battery_read_back") {
        source.replace("#define NO_SRAM", "")
            .replace("static uint8_t sram[SRAM_SIZE];", "static uint8_t sram[SRAM_SIZE], rtc[8];")
            .replace("id == 0 ? sram : NULL", "id == 0 ? sram : id == 1 ? rtc : NULL")
            .replace("id == 0 ? sizeof sram : 0", "id == 0 ? sizeof sram : id == 1 ? sizeof rtc : 0")
            .replace("marker = *(const unsigned char *)d; return true;",
                     "marker = *(const unsigned char *)d; if (getenv(\"POCKET_TEST_REFUSE_LOAD\")) { sram[0] = rtc[0] = 99; return false; } sram[0] = rtc[0] = marker; return true;")
    } else if name.contains("freeze_guard_stuck") {
        // A game that hung: the same picture every frame, whatever is pressed (RG556 01.12.2026, in a libretro core).
        source.replace("unsigned bar = frame % WIDTH;", "unsigned bar = 0; pressed = 0;")
    } else {
        source
    };
    std::fs::write(root.path().join("stub.c"), source).unwrap();
    assert!(Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(root.path().join("stub.so"))
        .arg(root.path().join("stub.c")).arg("-lm").status().unwrap().success());
    std::fs::write(root.path().join("Game.gb"), b"game").unwrap();
    let qualified = if name.contains("::") { name.to_string() } else { format!("save_safety::{name}") };
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &qualified, "--nocapture"])
        .env("POCKET_SAVE_SAFETY_CHILD", root.path()).env("POCKETUI_DATA", root.path()).env("POCKET_CORE_TEST", "1").env("TMPDIR", root.path()).output().unwrap();
    assert!(output.status.success(), "{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

/// Saturn cheats left on from an earlier session are in the game from its start, also with YabaSanshiro, which has no
/// cheat list before its graphics are there and dropped them.
#[test]
fn saturn_cheats_left_on_reach_yabasanshiro_once_its_graphics_are_there() {
    child("saturn_cheats_left_on_reach_yabasanshiro_once_its_graphics_are_there", |root| {
        let stub = include_str!("../../../scripts/crash-sweep/stub-core.c")
            .replace("\"crash-sweep stub\"", "\"YabaSanshiro\"")
            .replace("void retro_cheat_set(unsigned i, bool on, const char *code) { (void)i; (void)on; (void)code; }", r#"
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
void retro_cheat_set(unsigned i, bool on, const char *code) {
    unsigned long address = 0; unsigned short value = 0;
    if (access(getenv("STUB_GRAPHICS"), F_OK)) return;
    sscanf(code, "%08lX %04hX", &address, &value);
    FILE *f = fopen(getenv("STUB_CHEATS"), "a"); fprintf(f, "%08lX=%04X;", address, value); fclose(f);
}
"#);
        assert!(stub.contains("STUB_CHEATS") && stub.contains("\"YabaSanshiro\""));
        std::fs::write(root.join("saturn.c"), stub).unwrap();
        assert!(Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(root.join("stub.so")).arg(root.join("saturn.c")).arg("-lm").status().unwrap().success());
        let (graphics, got) = (root.join("graphics"), root.join("got"));
        std::env::set_var("STUB_GRAPHICS", &graphics);
        std::env::set_var("STUB_CHEATS", &got);
        std::env::set_var("POCKET_CHEATS_DB", root.join("db"));
        std::fs::create_dir_all(root.join("db/Sega - Saturn")).unwrap();
        std::fs::write(root.join("db/Sega - Saturn/Game.cht"), "cheat0_desc = \"Money\"\ncheat0_code = \"1605C942+270F+1605C944+270F\"\n").unwrap();
        let rom = root.join("Game.gb");
        assert!(pocket_ui::cheats::CheatMenu::load(&data_dir(), "saturn", &rom).unwrap().press(0));
        let mut app = app(root);
        app.video_src = ("saturn".into(), rom);
        // As `main` does before the window opens.
        app.apply_cheats();
        app.boot_turn();
        assert!(!got.exists(), "too early for this core");
        app.core.first_context().unwrap().start(|| std::fs::write(&graphics, "").unwrap()).unwrap();
        app.boot_turn();
        assert_eq!(std::fs::read_to_string(&got).unwrap_or_default(), "1605C942=270F;1605C944=270F;");
        assert_eq!(app.pixel_live.cheats, 1);
    });
}

/// The card says no only now, after the shelf's look at it was fine: the game doesn't go on without its moment by itself. The
/// player's process ends and leaves the question for the shelf, and the moment lies there as before.
#[test]
fn save_safety_a_continue_that_cannot_be_protected_goes_back_to_the_shelf() {
    const NAME: &str = "save_safety_a_continue_that_cannot_be_protected_goes_back_to_the_shelf";
    child(NAME, |root| {
        let auto = slots::auto_path(&root.join("Game"));
        if std::env::var_os("POCKET_SAVE_SAFETY_STARTS").is_some() {
            app(root).resume_moment();
            println!("the game went on");
            return;
        }
        pocket_ui::state_file::lay_out(&auto, &app(root).core.save_state().unwrap()).unwrap();
        let moment = std::fs::read(&auto).unwrap();
        let held = root.join("Game.pstate.auto.z.held");
        std::fs::create_dir(&held).unwrap();
        let start = |name: &str, value: &str| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("save_safety::{NAME}"), "--nocapture"])
                .env("POCKET_SAVE_SAFETY_STARTS", "1").env(name, value).output().unwrap()
        };
        let out = start("LC_ALL", "C");
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.code() == Some(1) && !said.contains("the game went on"), "played on without asking: {said}\n{}", String::from_utf8_lossy(&out.stderr));
        let notice = pocket_ui::notice::Notice::take_from(&root.join("pocket-core.error")).expect("the shelf hears of it");
        assert_eq!(pocket_ui::frozen::asked(notice.text()), Some(pocket_ui::moments::Blocked::InTheWay("Game.pstate.auto.z.held".into())));
        assert_eq!(std::fs::read(&auto).unwrap(), moment);
        // The player's answer.
        let out = start(pocket_ui::frozen::WITHOUT_CONTINUE_ENV, "1");
        assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("the game went on"));
        assert!(!root.join("pocket-core.error").exists());
        assert_eq!(std::fs::read(&auto).unwrap(), moment);
    });
}

#[test]
fn save_safety_failed_exit_never_announces_saved() {
    child("save_safety_failed_exit_never_announces_saved", |root| {
        let mut app = app(root);
        let auto = slots::auto_path(&app.states);
        std::fs::create_dir(&auto).unwrap(); // Atomic replacement fails, even when tests run as root.
        let legacy = pocket_ui::state_file::legacy_path(&auto).unwrap();
        let previous = app.core.save_state().unwrap();
        std::fs::write(&legacy, &previous).unwrap();
        assert!(!ends(&mut app, Quit::ForSwitch).0 && app.paused, "the game stays");
        assert!(!pocket_ui::fast_switch::requested(), "a failed exit save cannot announce saved");
        assert_eq!(std::fs::read(&legacy).unwrap(), previous, "failed quit keeps the earlier Auto");
        let notice = std::fs::read_to_string(root.join("pocket-core.error")).unwrap();
        assert!(notice.contains("Couldn't save latest progress"), "the shelf must explain the failed save: {notice}");
        std::fs::remove_dir(&auto).unwrap();
        assert!(ends(&mut app, Quit::ForSwitch).0);
        assert!(pocket_ui::fast_switch::requested(), "a later successful exit still permits fast switching");
        assert!(!root.join("pocket-core.error").exists(), "successful retry clears its old failure");
    });
}

/// A card that refuses the moment, and every wish there is: the game stays, paused, with its Before load, and its receipt says
/// the save failed. One order is one try at the save, however often it is asked. With the card working again the next
/// order ends it with the moment it was at. Only an emergency ends it anyway, and its receipt says what that cost.
#[test]
fn save_safety_every_wish_keeps_the_game_when_its_save_is_not_on_the_card() {
    child("save_safety_every_wish_keeps_the_game_when_its_save_is_not_on_the_card", |root| {
        for kind in [Quit::Save, Quit::ForSwitch, Quit::Confirm, Quit::Relaunch, Quit::Forced] {
            let _ = std::fs::remove_file(slots::auto_path(&root.join("Game")));
            let mut app = app(root);
            let auto = slots::auto_path(&app.states);
            std::fs::create_dir(&auto).unwrap(); // Atomic replacement fails, even when tests run as root.
            app.core.run(0);
            let at = app.core.save_state().unwrap();
            let one = slots::state_path(&app.states, 0);
            pocket_ui::state_file::lay_out(&one, &at).unwrap();
            app.load_slot(0);
            app.state_writer.wait();
            let undo = slots::undo_path(&app.states);
            assert!(undo.is_file(), "there is a Before load");
            app.pause_wait = true; // A Hardcore pause still waiting: Keep playing's `resume` must play on.
            let first = order(kind);
            let read = || exit_receipt::read_exit(&exit_receipt::file(), exit_receipt::own_pgid(), first.token.unwrap()).expect("a receipt");
            let ended = app.end_session(first);
            assert_eq!(ended, kind == Quit::Forced, "{kind:?}");
            assert!(matches!(read().verdict, exit_receipt::Verdict::Failed(_)) && read().alive != ended, "{kind:?}: {:?}", read());
            if ended {
                assert!(!undo.exists());
                continue;
            }
            assert!(app.paused && undo.is_file(), "{kind:?}: kept, paused, with everything it had");
            // Asked again, and its receipt gone: the same answer, and no second try even though the card works again.
            exit_receipt::clear(&exit_receipt::file());
            std::fs::remove_dir(&auto).unwrap();
            assert!(!app.end_session(first) && read().alive && !auto.exists(), "{kind:?}: one order is one try");
            app.early = Some("resume".into());
            app.handle_commands();
            assert!(!app.paused, "Keep playing plays on");
            app.early = Some("pause".into());
            app.handle_commands();
            let (ends, receipt) = ends(&mut app, kind);
            assert!(ends && receipt.saved(), "{kind:?}: {receipt:?}");
            assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), at, "{kind:?}: the very moment is on the card");
            assert!(!undo.exists(), "{kind:?}: the end is decided, Before load goes");
        }
    });
}

/// The player's own "Quit without saving": the game ends whatever the card does, no new Continue is written, and the one this
/// session started from is the next start's again. Continue switched off is another thing: a wish whose battery save has to
/// be there, or the game stays.
#[test]
fn save_safety_quit_without_saving_and_continue_switched_off_are_two_things() {
    child("save_safety_quit_without_saving_and_continue_switched_off_are_two_things", |root| {
        let auto = slots::auto_path(&root.join("Game"));
        let good = vec![9; 16];
        pocket_ui::state_file::lay_out(&auto, &good).unwrap();
        let mut app = app(root);
        app.resume();
        assert!(!auto.exists(), "the session started from it");
        app.core.run(0);
        let (ended, receipt) = ends(&mut app, Quit::Discard);
        assert!(ended && receipt.verdict == exit_receipt::Verdict::Discarded, "{receipt:?}");
        assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), good, "the Continue from before");
        assert!(!pocket_ui::fast_switch::requested());
        drop(app);

        let mut app = self::app(root);
        app.resume();
        app.core.run(0);
        let (ended, receipt) = ends(&mut app, Quit::SkipResume);
        assert!(ended && receipt.saved(), "{receipt:?}");
        assert!(!auto.exists(), "no start goes on from it");
        assert_eq!(pocket_ui::state_file::read(&slots::retry_auto_path(&auto)).unwrap(), good, "Load still has it");
    });
}

/// Quit before the game got its moment: nothing was played, so there is nothing to save and nothing to ask. The game ends, says
/// so and not that it saved, and the moment lies there as it did. Core options that need a new start wait: there is no moment
/// of this session to come back to.
#[test]
fn save_safety_a_quit_before_the_moment_is_in_is_no_save() {
    child("save_safety_a_quit_before_the_moment_is_in_is_no_save", |root| {
        let auto = slots::auto_path(&root.join("Game"));
        pocket_ui::state_file::lay_out(&auto, &[9; 16]).unwrap();
        let was = std::fs::read(&auto).unwrap();
        for (kind, over) in [(Quit::Relaunch, false), (Quit::Save, true), (Quit::ForSwitch, true), (Quit::Confirm, true)] {
            let mut app = app(root);
            app.moment_due = true;
            let (ended, receipt) = ends(&mut app, kind);
            assert_eq!(ended, over, "{kind:?}: {receipt:?}");
            assert!(!receipt.saved(), "{kind:?}: {receipt:?}");
            assert_eq!(receipt.verdict == exit_receipt::Verdict::Unplayed, over, "{kind:?}: {receipt:?}");
            assert!(!pocket_ui::fast_switch::requested(), "{kind:?}");
            drop(app);
            assert_eq!(std::fs::read(&auto).unwrap(), was, "{kind:?}: the next start's moment");
        }
    });
}

/// Core options that need a new start (`quit relaunch`, `core_reload`): the game ends only with its moment on the card, which the
/// new start goes on from. A card that refuses it, Hardcore, or a moment the freeze guard keeps leave the game as it is,
/// paused, for pocket-ui to give back.
#[test]
fn save_safety_quit_relaunch_ends_only_with_a_moment_to_come_back_to() {
    child("save_safety_quit_relaunch_ends_only_with_a_moment_to_come_back_to", |root| {
        let mut app = app(root);
        let auto = slots::auto_path(&app.states);
        std::fs::create_dir(&auto).unwrap(); // Atomic replacement fails, even when tests run as root.
        let (ended, receipt) = ends(&mut app, Quit::Relaunch);
        assert!(!ended && app.paused && !receipt.saved(), "the game ended under a save that failed: {receipt:?}");
        app.early = Some("resume".into());
        app.handle_commands();
        assert!(!app.paused, "the menu's Continue plays on in the same core");
        std::fs::remove_dir(&auto).unwrap();
        // Hardcore loads no moment at a start: ending here would throw away what was played since the last in-game save.
        app.hardcore = true;
        let (ended, receipt) = ends(&mut app, Quit::Relaunch);
        assert!(!ended && !receipt.saved(), "{receipt:?}");
        assert!(!auto.exists(), "nothing written in Hardcore");
        app.hardcore = false;
        let (ended, receipt) = ends(&mut app, Quit::Relaunch);
        assert!(ended && receipt.saved(), "{receipt:?}");
        assert!(auto.is_file(), "the moment the new start goes on from");
    });
}

/// The same for a core that gives no state: nothing would bring the player back, so the game stays.
#[test]
fn save_safety_quit_relaunch_keeps_a_core_that_gives_no_state() {
    child("save_safety_quit_relaunch_keeps_a_core_that_gives_no_state", |root| {
        std::env::set_var("POCKET_SAVE_REFUSE", "1");
        let mut app = app(root);
        let (ended, receipt) = ends(&mut app, Quit::Relaunch);
        assert!(!ended && !receipt.saved(), "ended without a moment: {receipt:?}");
        assert!(app.paused && !slots::auto_path(&app.states).exists());
    });
}

/// A battery save the card took but gives back cut short (review of the exit receipt): before, its bytes counted as
/// written, so no flush or quit wrote it again while the game didn't change it, and every power off kept refusing. Now
/// the next quit writes it again, whole, and confirms it.
#[test]
fn save_safety_battery_read_back_that_fails_is_written_again() {
    child("save_safety_battery_read_back_that_fails_is_written_again", |root| {
        let mut quit = |app: &mut App, kind| {
            let (ended, receipt) = ends(app, kind);
            assert_eq!(ended, receipt.saved(), "{receipt:?}");
            ended
        };
        let battery = root.join("Game.srm");
        let mut app = app(root);
        app.core.run(0);
        assert!(quit(&mut app, Quit::SkipResume));
        let whole = std::fs::read(&battery).expect("a battery save");
        // The card gives it back cut short (a write it acknowledged and then lost).
        std::fs::write(&battery, &whole[..whole.len() / 2]).unwrap();
        assert!(!quit(&mut app, Quit::Confirm), "not confirmed: kept");
        assert!(quit(&mut app, Quit::Confirm), "written again on the next try, whole, and confirmed");
        assert_eq!(std::fs::read(&battery).unwrap(), whole);
        // A save put there meanwhile (the file share), of its full size or shorter: not confirmed, and never written over
        // by the older memory, also not when the game ends.
        let shorter: Vec<u8> = whole[..whole.len() / 4].iter().map(|b| b ^ 0x5a).collect();
        std::fs::write(&battery, &shorter).unwrap();
        let (ended, receipt) = ends(&mut app, Quit::Confirm);
        assert!(!ended && receipt.verdict == exit_receipt::Verdict::Failed(Some(pocket_ui::save_trouble::Trouble::Conflict)), "{receipt:?}");
        let (ended, receipt) = ends(&mut app, Quit::SkipResume);
        assert!(!ended && !receipt.saved() && app.paused, "with Continue switched off the battery save is all there is: {receipt:?}");
        assert_eq!(std::fs::read(&battery).unwrap(), shorter, "a shorter imported save stays");
        let imported: Vec<u8> = whole.iter().map(|b| b ^ 0x5a).collect();
        std::fs::write(&battery, &imported).unwrap();
        assert!(!quit(&mut app, Quit::Confirm));
        let auto = slots::auto_path(&app.states);
        assert!(!slots::take_battery_unsaved(&auto), "no note that would put the older memory over it at the next start");
        drop(app);
        assert_eq!(std::fs::read(&battery).unwrap(), imported, "the imported save stays");
        assert_eq!(std::fs::read(root.join("Game.srm.conflict")).unwrap(), whole, "and this session's is beside it");
    });
}

/// The sleep save (`autosave`) leaves its receipt for pocket-ui's switch-off after sleeping: saved with the moment on the
/// card, failed when it isn't (before, pocket-ui went by the file's time).
#[test]
fn save_safety_sleep_save_leaves_its_receipt() {
    child("save_safety_sleep_save_leaves_its_receipt", |root| {
        let receipt = || exit_receipt::read_answer(&exit_receipt::autosave_file(), exit_receipt::own_pgid(), 5);
        let mut app = app(root);
        app.autosave(Some(5));
        assert!(receipt().is_some_and(|r| r.saved() && r.alive));
        let auto = slots::auto_path(&app.states);
        std::fs::remove_file(&auto).unwrap();
        std::fs::create_dir(&auto).unwrap(); // Atomic replacement fails, even when tests run as root.
        app.autosave(Some(5));
        assert!(receipt().is_some_and(|r| !r.saved()));
    });
}

/// Every quit leaves its receipt with its own number, and an order without one is only ever a wish to save.
#[test]
fn save_safety_every_quit_leaves_a_receipt() {
    child("save_safety_every_quit_leaves_a_receipt", |root| {
        for kind in [Quit::SkipResume, Quit::Save, Quit::ForSwitch, Quit::Confirm, Quit::Relaunch, Quit::Forced] {
            let mut app = app(root);
            app.core.run(0);
            let (ended, receipt) = ends(&mut app, kind);
            assert!(ended && receipt.saved(), "{kind:?}: {receipt:?}");
        }
        for (line, moment) in [("quit", true), ("quit handoff", true), ("quit confirm", true), ("quit relaunch", true), ("quit nosave", false)] {
            let auto = slots::auto_path(&root.join("Game"));
            let _ = std::fs::remove_file(&auto);
            let mut app = app(root);
            app.core.run(0);
            app.early = Some(line.into());
            let order = app.handle_commands().unwrap_or_else(|| panic!("{line}"));
            assert!(app.end_session(order), "{line}");
            assert_eq!(auto.is_file(), moment, "{line}");
        }
    });
}

#[test]
fn save_safety_failed_auto_never_enters_earlier() {
    child("save_safety_failed_auto_never_enters_earlier", |root| {
        let mut app = app(root);
        let auto = slots::auto_path(&app.states);
        let previous = app.core.save_state().unwrap();
        pocket_ui::state_file::lay_out(&auto, &previous).unwrap();
        let now = Instant::now();
        for n in 0..=2001 { app.timeline.play(now + Duration::from_millis(n * 150)); }
        assert!(app.timeline.due());
        std::env::set_var("POCKET_SAVE_REFUSE", "1");
        app.autosave(None);
        app.timeline.wait();
        assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), previous);
        assert_eq!(app.timeline.written().written, 0, "an older Auto must not masquerade as the new Earlier moment");
    });
}

#[test]
fn save_safety_core_input_gate_drops_shortcuts_and_a_last_dark_touch() {
    child("save_safety_core_input_gate_drops_shortcuts_and_a_last_dark_touch", |root| {
        use pocket_ui::pad::{Button, PadEvent};
        let mut app = app(root);
        for (enter, leave) in [("pause", "resume"), ("sleep", "wake"), ("screen off", "wake")] {
            app.early = Some(enter.into());
            app.handle_commands();
            {
                let mut hotkeys = app.ex.hotkeys.lock().unwrap();
                for (button, pressed) in [(Button::Mode, true), (Button::R1, true), (Button::R1, false), (Button::Mode, false)] {
                    hotkeys.feed(&PadEvent::Button { source: 0, button, pressed });
                }
            }
            if enter == "screen off" {
                // Arrives just before wake, after the last dark frame had already polled input.
                app.touch.feed(&pocket_ui::touch::TouchEvent { phase: pocket_ui::touch::Phase::Down, x: 0.2, y: 0.3 });
            }
            app.early = Some(leave.into());
            app.handle_commands();
            assert!(app.ex.hotkeys.lock().unwrap().take().is_empty(), "{enter}: no hidden save on resume");
            assert_eq!(app.touch.frame_for_game(false), None, "the final dark touch belongs to no game");
        }
    });
}

#[test]
fn save_safety_double_refusal_preserves_battery_and_moments_until_recovery() {
    child("save_safety_double_refusal_preserves_battery_and_moments_until_recovery", |root| {
        for recover in [true, false] {
            double_refusal(root, recover);
        }
    });
}

#[cfg(test)]
fn double_refusal(root: &Path, recover: bool) {
    let battery = root.join("Game.srm");
    let rtc = root.join("Game.rtc");
    let original = vec![7; 8192];
    std::fs::write(&battery, &original).unwrap();
    std::fs::write(&rtc, [7; 8]).unwrap();
    let mut app = app(root);
    let auto = slots::auto_path(&app.states);
    let slot = slots::state_path(&app.states, 0);
    let good = vec![4; 16];
    for path in [&auto, &slot] {
        pocket_ui::state_file::lay_out(path, &good).unwrap();
    }

    std::env::set_var("POCKET_TEST_REFUSE_LOAD", "1");
    app.load_slot(0);
    app.core.write_sram_in_background();
    let _ = app.core.write_sram();
    assert_eq!(std::fs::read(&battery).unwrap(), original, "flushes must preserve the battery save");
    assert_eq!(std::fs::read(&rtc).unwrap(), [7; 8], "flushes must preserve the cartridge clock");
    assert!(app.paused);
    for command in ["resume", "restart", "save", "autosave"] {
        app.early = Some(command.into());
        app.handle_commands();
    }
    assert!(app.paused);
    assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), good);
    assert_eq!(pocket_ui::state_file::read(&slot).unwrap(), good);

    let undo = slots::undo_path(&app.states);
    let before = pocket_ui::state_file::read(&undo).unwrap();
    app.load_slot(0);
    app.load_state_file(&root.join("missing.state"), "missing");
    assert!(app.paused);
    assert!(!app.save_auto().saved());
    assert_eq!(pocket_ui::state_file::read(&undo).unwrap(), before);

    if !recover {
        assert!(!app.save_exit_moment(exit_receipt::new_token()).saved());
        drop(app);
        assert_eq!(std::fs::read(&battery).unwrap(), original, "Quit and Drop must preserve the battery save");
        assert_eq!(std::fs::read(&rtc).unwrap(), [7; 8]);
        assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), good);
        return;
    }
    std::env::remove_var("POCKET_TEST_REFUSE_LOAD");
    app.load_slot(0);
    app.early = Some("resume".into());
    app.handle_commands();
    assert!(!app.paused);
    drop(app);
    let mut recovered = original;
    recovered[0] = 4;
    assert_eq!(std::fs::read(&battery).unwrap(), recovered);
    assert_eq!(std::fs::read(&rtc).unwrap(), [4, 7, 7, 7, 7, 7, 7, 7]);
}

/// A slot save hands its state to the writer thread and the game goes on (Brick 29.11.2026: a 40 MB PSP save held the
/// game 10 s, the sound ran dry). A Load right after it waits for the card and loads the new state, never an older one
/// or "empty"; a quit with a save still on its way writes it first.
#[test]
fn save_safety_slot_save_runs_beside_the_game_and_reaches_load_and_quit() {
    child("save_safety_slot_save_runs_beside_the_game_and_reaches_load_and_quit", |root| {
        let mut app = app(root);
        let hold = Arc::new(AtomicBool::new(true));
        let h = hold.clone();
        app.state_writer = pocket_ui::state_writer::StateWriter::start_with(move |job| {
            while h.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            pocket_ui::state_writer::write(&job.path, &job.state, job.preview.as_ref())
        });
        let release_soon = |hold: &Arc<AtomicBool>| {
            let h = hold.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                h.store(false, Ordering::SeqCst);
            })
        };
        let one = slots::state_path(&app.states, 0);
        let saved = app.core.save_state().unwrap();
        let t0 = Instant::now();
        app.save_slot(0);
        assert!(t0.elapsed() < Duration::from_secs(1), "the game thread must not wait for the card");
        assert!(!one.exists(), "the card is held: the save is still on its way");
        // The game goes on; Load slot 1 at once.
        assert!(app.core.load_state(&[42; 16]).is_ok());
        assert_ne!(app.core.save_state().unwrap(), saved);
        let r = release_soon(&hold);
        app.load_slot(0);
        r.join().unwrap();
        assert_eq!(app.core.save_state().unwrap(), saved, "the load must bring back the state just saved");
        assert_eq!(pocket_ui::state_file::read(&one).unwrap(), saved);

        hold.store(true, Ordering::SeqCst);
        assert!(app.core.load_state(&[43; 16]).is_ok());
        let two = slots::state_path(&app.states, 1);
        app.save_slot(1);
        assert!(!two.exists());
        let r = release_soon(&hold);
        assert!(app.end_session(order(Quit::Save)));
        r.join().unwrap();
        assert_eq!(pocket_ui::state_file::read(&two).unwrap(), vec![43; 16], "a quit never drops a slot save on its way");
    });
}

/// Brick 30.11.2026: a Load right after a Save held a PSP game 14.5 s, 5-10 s of it the synchronous Before load. Before
/// load is now written by the writer thread: the Load doesn't wait for the card, Load → Before load brings back what ran
/// before its file lands (from pocket-core's copy), the files land in the order taken, and Quit ends Before load.
#[test]
fn save_safety_before_load_is_written_beside_the_game_and_undo_works_before_it_lands() {
    child("save_safety_before_load_is_written_beside_the_game_and_undo_works_before_it_lands", |root| {
        let mut app = app(root);
        let one = slots::state_path(&app.states, 0);
        pocket_ui::state_file::lay_out(&one, &[5; 16]).unwrap();
        let hold = Arc::new(AtomicBool::new(true));
        let h = hold.clone();
        app.state_writer = pocket_ui::state_writer::StateWriter::start_with(move |job| {
            while h.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            pocket_ui::state_writer::write(&job.path, &job.state, job.preview.as_ref())
        });
        assert!(app.core.load_state(&[42; 16]).is_ok());
        let undo = slots::undo_path(&app.states);
        let t0 = Instant::now();
        app.load_slot(0);
        assert!(t0.elapsed() < Duration::from_secs(1), "the Load must not wait for Before load's write");
        assert_eq!(app.core.save_state().unwrap(), vec![5; 16], "the slot's moment is loaded");
        assert!(!undo.exists(), "the card is held: Before load is still on its way");
        let t0 = Instant::now();
        app.load_named("undo");
        assert!(t0.elapsed() < Duration::from_secs(1), "Load → Before load must not wait for its own write");
        assert_eq!(app.core.save_state().unwrap(), vec![42; 16], "Before load brings back what ran, before its file lands");
        hold.store(false, Ordering::SeqCst);
        app.state_writer.wait();
        assert_eq!(pocket_ui::state_file::read(&undo).unwrap(), vec![5; 16], "the newest Before load lands last (a swap)");
        assert!(app.end_session(order(Quit::Save)));
        assert!(!undo.exists(), "Quit ends Before load");
    });
}

/// A slot save that fails on the card (full) while a Load of that slot waits for it: the Load stops with "Couldn't save
/// slot 1" and the game stays where it is, instead of loading the older state the failed save was meant to replace.
#[test]
fn save_safety_a_load_behind_a_failed_slot_save_keeps_the_game() {
    child("save_safety_a_load_behind_a_failed_slot_save_keeps_the_game", |root| {
        let mut app = app(root);
        let one = slots::state_path(&app.states, 0);
        pocket_ui::state_file::lay_out(&one, &[5; 16]).unwrap();
        let hold = Arc::new(AtomicBool::new(true));
        let h = hold.clone();
        app.state_writer = pocket_ui::state_writer::StateWriter::start_with(move |_| {
            while h.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
        });
        assert!(app.core.load_state(&[42; 16]).is_ok());
        app.save_slot(0);
        let h = hold.clone();
        let r = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            h.store(false, Ordering::SeqCst);
        });
        app.load_slot(0);
        r.join().unwrap();
        assert_eq!(app.core.save_state().unwrap(), vec![42; 16], "the older slot state must not replace the game");
        assert_eq!(pocket_ui::state_file::read(&one).unwrap(), vec![5; 16], "the slot keeps its older state");
        assert!(!slots::undo_path(&app.states).exists(), "no Load happened, so no Before load either");

        // The failed save already finished before the Load (its toast not yet shown): the same.
        app.save_slot(0);
        app.state_writer.wait();
        app.load_slot(0);
        assert_eq!(app.core.save_state().unwrap(), vec![42; 16], "a finished, unreported failure stops the Load too");

        // A game frame showed the failure's toast before the Load. The Load still stops once and says
        // so again; a second Load is the player's choice of the older state.
        app.save_slot(0);
        app.state_writer.wait();
        let _ = app.state_write_results();
        app.load_slot(0);
        assert_eq!(app.core.save_state().unwrap(), vec![42; 16], "a failure a frame already reported stops the Load too");
        app.load_slot(0);
        assert_eq!(app.core.save_state().unwrap(), vec![5; 16], "Load pressed again loads the older state");

        // A failed save, then one that gets through: the Load brings back the newer one.
        let fail_next = Arc::new(AtomicBool::new(true));
        let f = fail_next.clone();
        app.state_writer = pocket_ui::state_writer::StateWriter::start_with(move |job| {
            if f.swap(false, Ordering::SeqCst) {
                return Err(std::io::Error::from_raw_os_error(libc::ENOSPC));
            }
            pocket_ui::state_writer::write(&job.path, &job.state, job.preview.as_ref())
        });
        app.save_slot(0);
        app.state_writer.wait();
        assert!(app.core.load_state(&[44; 16]).is_ok());
        app.save_slot(0);
        assert!(app.core.load_state(&[45; 16]).is_ok());
        app.load_slot(0);
        assert_eq!(app.core.save_state().unwrap(), vec![44; 16], "the newer save got through: the Load goes ahead");
    });
}

/// `secs` of plain play fed to Continue's freeze guard as `step` feeds it, the player trying A, B and Up in turn.
fn play_pressing(app: &mut App, secs: u32) {
    // A, Start and Up (libretro's joypad bits).
    const TRY: [u16; 3] = [1 << 8, 1 << 3, 1 << 4];
    for i in 0..secs * 60 {
        let buttons = if i % 90 < 5 { TRY[(i / 90) as usize % TRY.len()] } else { 0 };
        let (frame, ..) = app.core.run_with(buttons, pocket_ui::libretro::AV_ALL);
        app.freeze.play(Duration::from_micros(16_667), u32::from(buttons), frame.as_ref().map(|f| f.data.as_slice()), || frame.as_ref().is_some_and(frame_lit));
        if frame.is_some() {
            app.last_frame = frame;
        }
    }
}

/// Continue's freeze guard with a frozen game in a real core: the Quit keeps the Continue the session started from,
/// writes nothing, and leaves the shelf its line.
#[test]
fn save_safety_freeze_guard_stuck_game_keeps_the_continue() {
    child("save_safety_freeze_guard_stuck_game_keeps_the_continue", |root| {
        let mut app = app(root);
        let auto = slots::auto_path(&app.states);
        let good = app.core.save_state().unwrap();
        pocket_ui::state_file::lay_out(&auto, &good).unwrap();
        app.resume();
        assert!(!auto.exists(), "the session started from it");
        play_pressing(&mut app, 40);
        assert!(app.freeze.stuck(), "{}", app.freeze.line());
        assert_eq!(ends(&mut app, Quit::Forced), (true, exit_receipt::Receipt { pgid: exit_receipt::own_pgid(), verdict: exit_receipt::Verdict::Frozen, alive: false }));
        assert!(!root.join("pocket-core.save-trouble").exists(), "nothing failed: no save-trouble notice");
        assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), good, "Continue is the moment the session started from");
        assert!(!slots::taken_auto_path(&auto).exists());
        assert!(!slots::prev_path(&auto).exists(), "nothing rotated");
        assert_eq!(pocket_ui::freeze_guard::take_kept(&root.join("pocket-core.stuck-kept")), Some(pocket_ui::freeze_guard::KEPT));
    });
}

/// The power off's `quit confirm` of a game that looks frozen: the freeze guard keeps the Continue, and the receipt says
/// so (frozen), keeping the game for the question. Before, a kept Continue was a confirmed save and the handheld switched
/// off with the older moment and no word (review of the exit receipt).
#[test]
fn save_safety_freeze_guard_stuck_quit_confirm_keeps_the_game() {
    child("save_safety_freeze_guard_stuck_quit_confirm_keeps_the_game", |root| {
        let mut app = app(root);
        let auto = slots::auto_path(&app.states);
        let good = app.core.save_state().unwrap();
        pocket_ui::state_file::lay_out(&auto, &good).unwrap();
        app.resume();
        play_pressing(&mut app, 40);
        assert!(app.freeze.stuck(), "{}", app.freeze.line());
        for kind in [Quit::Confirm, Quit::Save, Quit::ForSwitch, Quit::Relaunch] {
            let (ended, receipt) = ends(&mut app, kind);
            assert!(!ended && receipt.verdict == exit_receipt::Verdict::Frozen, "{kind:?}: kept for the question: {receipt:?}");
            // The game goes on, and so does its session: the moment it started from is still its own.
            assert_eq!(pocket_ui::state_file::read(&slots::taken_auto_path(&auto)).unwrap(), good, "{kind:?}");
        }
        // The player's answer to that question: the Continue before it is the next start's again.
        assert!(ends(&mut app, Quit::Discard).0);
        assert_eq!(pocket_ui::state_file::read(&auto).unwrap(), good, "the Continue before it stays");
        assert!(!slots::taken_auto_path(&auto).exists());
    });
}

/// The same with a game that runs (its picture moves): the new Continue is written and the one it replaces is
/// Previous quit; the session's second save (a sleep, then Quit) doesn't move Previous quit again.
#[test]
fn save_safety_freeze_guard_running_game_keeps_the_previous_quit() {
    child("save_safety_freeze_guard_running_game_keeps_the_previous_quit", |root| {
        let mut app = app(root);
        let auto = slots::auto_path(&app.states);
        let good = app.core.save_state().unwrap();
        pocket_ui::state_file::lay_out(&auto, &good).unwrap();
        app.resume();
        play_pressing(&mut app, 40);
        assert!(!app.freeze.stuck(), "{}", app.freeze.line());
        assert_eq!(app.save_auto().moment, MomentSaved::Written);
        assert_eq!(pocket_ui::state_file::read(&slots::prev_path(&auto)).unwrap(), good);
        let first = pocket_ui::state_file::read(&auto).unwrap();
        play_pressing(&mut app, 2);
        assert_eq!(app.save_exit_moment(exit_receipt::new_token()).moment, MomentSaved::Written);
        assert_eq!(pocket_ui::state_file::read(&slots::prev_path(&auto)).unwrap(), good, "still the Continue the session found");
        assert_ne!(pocket_ui::state_file::read(&auto).unwrap(), first);
        assert_eq!(pocket_ui::freeze_guard::take_kept(&root.join("pocket-core.stuck-kept")), None);
        let set = pocket_ui::states::StateSet::pocket_core(&app.states);
        assert_eq!(set.load_targets()[..2], [pocket_ui::states::Target::Auto, pocket_ui::states::Target::Prev]);
    });
}

#[cfg(feature = "brick")]
#[test]
fn baseos_panel_refresh_updates_pocket_core_period_pacer_and_reapplies_after_wake() {
    child("baseos_panel_refresh_updates_pocket_core_period_pacer_and_reapplies_after_wake", |root| {
        let mut app = app(root);
        let panel = root.join("baseos_panel");
        std::fs::create_dir_all(&panel).unwrap();
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("safe_min_mhz"), "48000\n").unwrap();
        std::fs::write(panel.join("safe_max_mhz"), "60500\n").unwrap();
        std::fs::write(panel.join("stock_mhz"), "59569\n").unwrap();
        std::fs::write(panel.join("allow_unsafe"), "0\n").unwrap();
        std::fs::write(panel.join("reset"), "").unwrap();

        app.panel_refresh = pocket_ui::baseos::PanelRefresh::open_under(root.to_path_buf(), panel.clone());
        assert!(app.panel_refresh.is_some());

        // Without readable disp/attr/sys, panel refresh stays conservative, never writes `refresh_mhz`,
        // AND queues a bounded retry so subsequent frames catch up automatically via `flush_pending()`.
        app.core.av.timing.fps = 59.7275;
        app.apply_display_refresh(true);
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59569");
        assert!(app.panel_refresh.as_ref().unwrap().has_pending(), "transiently unreadable disp/attr/sys must queue retry");

        // Confirm LCD ownership in disp/attr/sys: `flush_pending()` (run per frame in pocket-core) catches
        // up cleanly without needing another AV event, applying 59.728 Hz + 1:1 VBlank lock!
        let disp_sys = root.join(pocket_ui::baseos::DISP_SYS_REL);
        std::fs::create_dir_all(disp_sys.parent().unwrap()).unwrap();
        std::fs::write(&disp_sys, "screen 0:\nlcd output(640x480)\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(270));
        let applied = app.panel_refresh.as_mut().unwrap().flush_pending();
        assert_eq!(applied, Some(59_728), "flush_pending() must apply deferred target mHz once lcd output is readable");
        app.set_display_mhz(applied.unwrap());
        let hz = 1.0 / app.period.as_secs_f64();
        assert!((hz - 59.728).abs() < 0.002, "expected 59.728 Hz, got {hz:.4} Hz");
        assert_eq!(app.pacer.refreshes_per_frame(), Some(1), "1:1 VBlank pacing lock");
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "59728");

        // PAL 50.000 fps: switches panel to 50000 mHz and locks 1:1 VBlank (zero 50->60 Hz pulldown).
        app.core.av.timing.fps = 50.0;
        app.apply_display_refresh(true);
        let hz_pal = 1.0 / app.period.as_secs_f64();
        assert!((hz_pal - 50.0).abs() < 0.002, "expected 50.000 Hz, got {hz_pal:.4} Hz");
        assert_eq!(app.pacer.refreshes_per_frame(), Some(1));
        assert_eq!(std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(), "50000");

        // Simulate kernel suspend reset back to stock 59569 mHz -> Wake into pause -> Resume re-applies 50000 mHz.
        std::fs::write(panel.join("refresh_mhz"), "59569\n").unwrap();
        app.paused = true;
        app.panel_refresh.as_mut().unwrap().mark_needs_reapply();
        app.after_pause();
        assert_eq!(
            std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(),
            "59569",
            "staying paused waits until resume to re-apply"
        );
        app.paused = false;
        app.after_pause();
        assert_eq!(
            std::fs::read_to_string(panel.join("refresh_mhz")).unwrap().trim(),
            "50000",
            "resuming after wake re-applies exact 50000 mHz"
        );

        // Clean teardown resets stock timings via reset node.
        app.panel_refresh.as_mut().unwrap().reset();
        assert_eq!(std::fs::read_to_string(panel.join("reset")).unwrap().trim(), "1");
        assert_eq!(std::fs::read_to_string(panel.join("allow_unsafe")).unwrap().trim(), "0");
    });
}
