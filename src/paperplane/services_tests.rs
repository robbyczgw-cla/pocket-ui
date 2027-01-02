//! With stand-ins for the system's helpers and services, in a tree of their own. The services are real processes that lead their
//! own session, as the system's do.
use super::*;
use crate::testutil::{write_executable, TestDir};
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};

/// A system with both services; `calls` in the tree lists what its helpers were asked.
pub(crate) fn system(name: &str) -> (Place, TestDir) {
    let dir = TestDir::new(&format!("pp-services-{name}"));
    let place = Place::at(dir.to_path_buf());
    for (file, body) in [("etc/ppwifi/device.conf", ""), ("run/ppnet/.keep", "")] {
        fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
        fs::write(dir.join(file), body).unwrap();
    }
    for s in [&SYNCTHING, &TAILSCALE] {
        for folder in [s.run, s.games, "lib/paperplane", "usr/sbin"] {
            fs::create_dir_all(dir.join(folder)).unwrap();
        }
        for p in s.programs {
            write_executable(&dir.join(p), "#!/bin/sh\n".to_string());
        }
        // Saves the switch as the system does; what it starts is the test's own.
        let (root, games) = (dir.display(), s.games);
        write_executable(
            &place.helper(s.helper),
            format!("#!/bin/sh\necho \"{} $*\" >>{root}/calls\ncase $1 in on) echo 1;; off) echo 0;; *) exit 0;; esac >{root}/{games}/enabled\n", s.helper),
        );
    }
    write_executable(&place.helper("ppnet"), format!("#!/bin/sh\necho \"ppnet $*\" >>{root}/calls\nrm -rf {root}/run/ppnet/pending\n", root = dir.display()));
    (place, dir)
}

pub(crate) fn calls(dir: &TestDir) -> String {
    fs::read_to_string(dir.join("calls")).unwrap_or_default()
}

/// A running service that counts in a file for as long as it isn't stopped.
pub(crate) struct Runs(Child, PathBuf);

impl Runs {
    pub(crate) fn start(place: &Place, s: &Service) -> Runs {
        let count = place.run_file(s, "count");
        // The kernel names a process after its file, so the shell gets the service's name.
        let program = place.run_file(s, s.comm);
        if !program.exists() {
            std::os::unix::fs::symlink("/bin/bash", &program).unwrap();
        }
        let mut cmd = Command::new(&program);
        // It waits at a pipe nobody writes to. A `sleep` stopped on its way into its program would leave the shell unstoppable.
        let pipe = place.run_file(s, "pipe");
        if !pipe.exists() {
            let name = std::ffi::CString::new(pipe.as_os_str().as_encoded_bytes()).unwrap();
            // SAFETY: mkfifo(2) with a path that ends in a zero byte.
            assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        }
        cmd.args(["-c", "exec 3<>\"$1\"; while :; do echo x >>\"$0\"; read -t 0.01 -u 3; done"]).arg(&count).arg(&pipe).stdin(Stdio::null());
        // SAFETY: setsid(2) is async-signal-safe.
        unsafe { cmd.pre_exec(|| if libc::setsid() < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
        let child = cmd.spawn().unwrap();
        fs::write(place.run_file(s, "pid"), format!("{}\n", child.id())).unwrap();
        let runs = Runs(child, count);
        assert!(runs.writes(), "{} doesn't run", s.comm);
        assert!(place.running(s));
        runs
    }

    fn written(&self) -> u64 {
        fs::metadata(&self.1).map_or(0, |m| m.len())
    }

    /// Whether it writes anything from here on.
    pub(crate) fn writes(&self) -> bool {
        let before = self.written();
        let limit = Instant::now() + Duration::from_secs(5);
        while Instant::now() < limit {
            if self.written() > before {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    pub(crate) fn still(&self) -> bool {
        std::thread::sleep(Duration::from_millis(100));
        let before = self.written();
        std::thread::sleep(Duration::from_millis(300));
        self.written() == before
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        // SAFETY: the process group is the one made in `start`; its leader hasn't been waited for yet.
        unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

#[test]
fn a_row_needs_the_whole_service() {
    let (place, dir) = system("available");
    assert!(place.available(&SYNCTHING) && place.available(&TAILSCALE));
    for (gone, syncthing, tailscale) in [
        ("usr/sbin/syncthing", false, true),
        ("lib/paperplane/ppsync", false, true),
        ("usr/sbin/tailscaled", true, false),
        ("usr/sbin/tailscale", true, false),
        ("lib/paperplane/ppts", true, false),
        ("lib/paperplane/ppnet", false, false),
        // An RG28XX has no Wi-Fi.
        ("etc/ppwifi/device.conf", false, false),
    ] {
        let (from, to) = (dir.join(gone), dir.join("away"));
        fs::rename(&from, &to).unwrap();
        assert_eq!((place.available(&SYNCTHING), place.available(&TAILSCALE)), (syncthing, tailscale), "without {gone}");
        fs::rename(&to, &from).unwrap();
    }
}

#[test]
fn the_rows_follow_the_image() {
    let (_place, dir) = system("rows");
    let root = dir.to_path_buf();
    crate::paperplane::check_hosts_with(
        |cmd, _| {
            cmd.env("PAPERPLANE_ROOT", &root);
        },
        |h| {
            for key in ["sync", "syncthing", "tailscale"] {
                assert!(!crate::paperplane::hides(key), "{key} on {h}");
            }
            assert_eq!(crate::paperplane::hides("timezone"), h == "paperplane");
        },
    );
}

#[test]
fn syncthing_stands_still_for_the_whole_game_and_tailscale_goes_on() {
    let (place, dir) = system("game");
    let (sync, tail) = (Runs::start(&place, &SYNCTHING), Runs::start(&place, &TAILSCALE));
    let keeper = Keeper::new(place.clone());
    keeper.hold(Why::Game, false).unwrap();
    assert!(sync.still() && tail.writes());
    assert_eq!(fs::read_to_string(dir.join(HELD)).unwrap(), format!("{}\n", std::process::id()), "the system starts nothing meanwhile");
    // A restart of the game to apply an option asks again.
    keeper.hold(Why::Game, false).unwrap();
    keeper.release(Why::Game);
    assert!(sync.writes());
    assert!(!dir.join(HELD).exists() && !dir.join(REASON).exists());
    assert_eq!(calls(&dir), "", "nothing was held back");
}

#[test]
fn a_start_held_back_by_the_game_comes_after_it() {
    let (place, dir) = system("pending");
    let keeper = Keeper::new(place.clone());
    keeper.hold(Why::Game, false).unwrap();
    // Wi-Fi came back in the middle of the game: the system saw HELD and only took a note.
    fs::create_dir_all(dir.join(PENDING)).unwrap();
    fs::write(dir.join(PENDING).join("sync"), "").unwrap();
    assert!(place.sync_pending());
    keeper.release(Why::Game);
    keeper.wait_for_start();
    assert_eq!(calls(&dir), "ppnet release\n");
}

#[test]
fn a_restore_outlasts_a_game_and_waits_for_the_last_write() {
    let (place, dir) = system("restore");
    let sync = Runs::start(&place, &SYNCTHING);
    let keeper = Keeper::new(place.clone());
    keeper.hold(Why::Restore, true).unwrap();
    assert_eq!(place.pid(&SYNCTHING).unwrap().1, 'T', "it stands still by now, not soon");
    assert_eq!(fs::read_to_string(dir.join(REASON)).unwrap(), "restore\n");
    keeper.hold(Why::Game, false).unwrap();
    keeper.release(Why::Game);
    assert!(sync.still());
    keeper.release(Why::Restore);
    assert!(sync.writes());
}

#[test]
fn a_restore_is_refused_when_syncthing_cannot_be_kept_away() {
    let (place, dir) = system("refused");
    let sync = Runs::start(&place, &SYNCTHING);
    fs::remove_dir_all(dir.join("run/ppnet")).unwrap();
    fs::write(dir.join("run/ppnet"), "no folder").unwrap();
    let keeper = Keeper::new(place);
    assert!(keeper.hold(Why::Restore, true).is_err());
    assert!(sync.writes(), "and Syncthing isn't left standing");
}

/// pocket-ui ended in the middle: the next one finds Syncthing stopped.
#[test]
fn what_a_lost_session_left_standing_goes_on_unless_a_restore_waits() {
    for busy in [false, true] {
        let (place, dir) = system("lost");
        let sync = Runs::start(&place, &SYNCTHING);
        let lost = Keeper::new(place.clone());
        lost.hold(Why::Game, false).unwrap();
        assert!(sync.still());
        fs::write(dir.join(HELD), "1\n").unwrap();
        let next = Keeper::new(place);
        next.recover(busy);
        if busy {
            assert!(sync.still());
            assert_eq!(fs::read_to_string(dir.join(HELD)).unwrap(), format!("{}\n", std::process::id()));
            next.release(Why::Restore);
        }
        assert!(sync.writes(), "a restore waits: {busy}");
        assert!(!dir.join(HELD).exists());
    }
}

/// The files in RAM and the switch on GAMES can be missing, cut short or full of rubbish.
#[test]
fn a_damaged_file_reads_as_off_and_signals_nobody() {
    let (place, dir) = system("damaged");
    let sync = Runs::start(&place, &SYNCTHING);
    let (pid, switch) = (place.run_file(&SYNCTHING, "pid"), place.games_file(&SYNCTHING, "enabled"));
    for bytes in [None, Some(&b""[..]), Some(b"\n"), Some(b"\xff\xfe\0"), Some(b"-1\n"), Some(b"0\n"), Some(b"1\n"), Some(b"99999999999999\n")] {
        for file in [&pid, &switch] {
            let _ = fs::remove_file(file);
            if let Some(b) = bytes {
                fs::write(file, b).unwrap();
            }
        }
        assert!(!place.running(&SYNCTHING), "{bytes:?}");
        assert_eq!(place.enabled(&SYNCTHING), bytes == Some(b"1\n"), "{bytes:?}");
        place.signal(&SYNCTHING, libc::SIGSTOP);
    }
    assert!(sync.writes());
    // PENDING is no folder: nothing was held back.
    fs::write(dir.join(PENDING), "").unwrap();
    assert!(!place.sync_pending());
}

#[test]
fn a_number_that_belongs_to_another_program_now_gets_no_signal() {
    let (place, _dir) = system("reused");
    let other = Runs::start(&place, &TAILSCALE);
    fs::write(place.run_file(&SYNCTHING, "pid"), format!("{}\n", other.0.id())).unwrap();
    assert!(!place.running(&SYNCTHING));
    Keeper::new(place).hold(Why::Game, true).unwrap();
    assert!(other.writes());
}

#[test]
fn the_folders_lie_below_games_for_syncthing() {
    for (ours, theirs) in [
        ("/storage/roms", "/mnt/games/Roms"),
        ("/storage/roms/bios", "/mnt/games/Roms/bios"),
        ("/storage/roms/savestates", "/mnt/games/Saves/savestates"),
        ("/storage/.config/pocket-ui/library-sync", "/mnt/games/pocket-ui/storage/.config/pocket-ui/library-sync"),
        ("/elsewhere", "/elsewhere"),
    ] {
        assert_eq!(Place::synced_path(ours), theirs);
    }
}

/// Whatever pocket-ui shares or thinks is on: Syncthing may have been turned on elsewhere, or start in the middle of the game.
#[test]
fn every_game_and_restore_on_this_system_holds_syncthing() {
    use crate::sync::{self, Prefs};
    let roots = TestDir::new("pp-services-hosts");
    crate::paperplane::check_hosts_with(
        |cmd, _| {
            cmd.env("PAPERPLANE_ROOT", roots.join("root"));
        },
        |h| {
            if h != "paperplane" {
                return;
            }
            let (_, tree) = system("hosts");
            let root = PathBuf::from(std::env::var_os("PAPERPLANE_ROOT").unwrap());
            std::os::unix::fs::symlink(&*tree, &root).unwrap();
            let place = Place::here();
            let runs = Runs::start(&place, &SYNCTHING);
            sync::hold_for_game(&Prefs::default(), "gba");
            let in_game = runs.still();
            sync::game_ended();
            let after = runs.writes();
            let hold = sync::hold_for_restore(&[], false).unwrap();
            let in_restore = runs.still();
            // Left unfinished: Syncthing must not touch the saves before the restore is through.
            hold.finish(true);
            let unfinished = runs.still();
            sync::hold_for_restore(&[], true).unwrap().finish(false);
            let done = runs.writes();
            drop(runs);
            fs::remove_file(root).unwrap();
            assert_eq!([in_game, after, in_restore, unfinished, done], [true; 5]);
        },
    );
}

/// Without a network the system runs no Syncthing: the saves wait, and nothing is wrong. Only a failed start is.
#[test]
fn the_end_of_a_game_without_a_network_is_no_error() {
    use crate::sync::{after_game, CurlApi, Outcome, Prefs, Skip};
    let (_place, dir) = system("offline");
    let root = dir.to_path_buf();
    crate::paperplane::check_hosts_with(
        |cmd, _| {
            cmd.env("PAPERPLANE_ROOT", &root);
        },
        |h| {
            if h != "paperplane" {
                return;
            }
            let place = Place::here();
            let prefs = Prefs { enabled: true, ..Prefs::default() };
            let cfg = crate::sync::Config::parse(include_str!("../fixtures/syncthing-pocket.xml")).unwrap();
            for (state, expected) in [("off", Outcome::Waiting), ("failed", Outcome::Skipped(Skip::NotRunning))] {
                fs::write(place.run_file(&SYNCTHING, "state"), format!("{state}\n")).unwrap();
                let (tx, rx) = std::sync::mpsc::channel();
                assert!(after_game(prefs.clone(), None, "/storage/roms/gba/Game.gba".into(), CurlApi::new(&cfg), move |o| tx.send(o).unwrap()));
                assert_eq!(rx.recv_timeout(Duration::from_secs(20)).unwrap(), expected, "{state}");
            }
        },
    );
}

#[test]
fn syncthing_gets_the_folders_below_games_on_this_system_alone() {
    crate::paperplane::check_hosts(|h| {
        let json = crate::sync::folder_json(&crate::sync::Share::States.dirs()[0], "ME", &[]);
        let path = if h == "paperplane" { "/mnt/games/Saves/savestates" } else { "/storage/roms/savestates" };
        assert!(json.contains(&format!("\"path\":\"{path}\"")), "{h}: {json}");
    });
}

/// `ppsync` with a `first_config` that makes the login every device has, and Syncthing's `generate`.
fn with_first_config(place: &Place, dir: &TestDir) {
    let root = dir.display();
    write_executable(
        &place.helper("ppsync"),
        format!(
            r#"#!/bin/sh
R={root}/run/ppsync GAMES_DIR={root}/mnt/games/PaperPlane/sync BIN={root}/usr/sbin/syncthing
DB=$GAMES_DIR/db DEFAULT_PW=$GAMES_DIR/default-gui-hash
first_config() {{
    echo key >"$GAMES_DIR/key.pem"
    echo everyones >"$DEFAULT_PW"
    printf '<user>paperplane</user>\n<password>everyones</password>\n' >"$GAMES_DIR/config.xml"
}}
[ "${{PPSYNC_SOURCE_ONLY:-}}" = 1 ] && return 0
echo "$1 $(tr -d '\n' <"$GAMES_DIR/config.xml")" >>{root}/calls
case $1 in on) echo 1; echo failed >"$R/state" ;; off) echo 0 ;; esac >"$GAMES_DIR/enabled"
"#
        ),
    );
    write_executable(
        &dir.join("usr/sbin/syncthing"),
        format!(
            r#"#!/bin/sh
echo "$*" >>{root}/args
pass=$(cat)
case $(cat {root}/how 2>/dev/null) in fails) exit 1 ;; idle) exit 0 ;; esac
printf '<user>pocket</user>\n<password>%s-hashed</password>\n' "$pass" >{root}/mnt/games/PaperPlane/sync/config.xml
"#
        ),
    );
}

/// The web interface is open to the network from the first start on, so at that moment the login has to be ours already.
#[test]
fn syncthing_never_starts_with_the_login_every_device_has() {
    let (place, dir) = system("login");
    with_first_config(&place, &dir);
    let password = dir.join("password");
    fs::write(&password, "otter-cedar\n").unwrap();
    let enable = || {
        let _ = fs::remove_file(dir.join("calls"));
        let result = crate::sync::enable_on_paperplane(&place, &password);
        (result, calls(&dir))
    };
    let ours = "<user>pocket</user><password>otter-cedar-hashed</password>";
    // No login of ours: it isn't started at all, now or by the system later. What such an attempt leaves behind (also one that
    // lost its power there) is put right by the next.
    for how in ["fails", "idle"] {
        fs::write(dir.join("how"), how).unwrap();
        assert_eq!(enable(), (Err(SYNC_DID_NOT_START.into()), String::new()), "{how}");
        assert!(fs::read_to_string(place.games_file(&SYNCTHING, "config.xml")).unwrap().contains("everyones"));
        assert!(!place.enabled(&SYNCTHING));
    }
    fs::remove_file(dir.join("how")).unwrap();
    // This stand-in gives up after its start, so it goes off again.
    assert_eq!(enable(), (Err(SYNC_DID_NOT_START.into()), format!("on {ours}\noff {ours}\n")));
    fs::write(&password, "").unwrap();
    assert_eq!(enable().1, "", "no password, no start");
    let args = fs::read_to_string(dir.join("args")).unwrap();
    assert!(args.contains("--gui-user=pocket") && !args.contains("otter"), "{args}");
}

/// The page keeps saying Shared (`a_share_changes_only_once_syncthing_has_taken_it`), as Syncthing still has the folder.
#[test]
fn a_share_cannot_be_changed_while_syncthing_is_away_or_stands_still() {
    use crate::sync::{apply_share, Share, PLAYING};
    let (_place, dir) = system("share");
    let root = dir.to_path_buf();
    crate::paperplane::check_hosts_with(
        |cmd, _| {
            cmd.env("PAPERPLANE_ROOT", &root);
        },
        |h| {
            if h != "paperplane" {
                return;
            }
            let place = Place::here();
            let config = place.games_file(&SYNCTHING, "config.xml");
            fs::write(&config, include_str!("../fixtures/syncthing-pocket.xml")).unwrap();
            for on in [false, true] {
                assert!(apply_share(Share::States, on).is_err(), "no Syncthing runs");
                keeper().hold(Why::Game, false).unwrap();
                assert_eq!(apply_share(Share::States, on), Err(PLAYING.into()));
                keeper().release(Why::Game);
            }
        },
    );
}

/// `game-end` starts a Syncthing that was held back, and a Tailscale is left for the next pocket-ui.
#[test]
fn what_was_held_back_and_never_started_starts_with_the_next_pocket_ui() {
    let (place, dir) = system("left-pending");
    fs::create_dir_all(dir.join(PENDING)).unwrap();
    fs::write(dir.join(PENDING).join("ts"), "").unwrap();
    let keeper = Keeper::new(place);
    keeper.recover(false);
    let limit = Instant::now() + Duration::from_secs(10);
    while calls(&dir).is_empty() && Instant::now() < limit {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(calls(&dir), "ppnet release\n");
}
