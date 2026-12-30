//! The automatic cover download on a card that answers slowly (`auto_covers::run`, `App::auto_covers`).
//!
//! A player with 6,514 games on a microSD card had pocket-ui stand still after its start, after every game and in the
//! menus: it asked the card for every game's pictures before the thread that downloads them began. The journey plays
//! that with a `.missing` list that is a named pipe: whoever reads it waits for as long as the test wants.
//!
//! Needs python3 on Linux without a compositor (scripts/wayland-stub.py).
#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use pocket_ui::auto_covers::{self, AutoCovers, Ended, Event, Next};
use pocket_ui::game_pictures::{Fetched, Kind, Remote};
use pocket_ui::{covers, media_place};

include!("common/root.rs");
#[path = "common/executable.rs"]
mod executable;

/// `covers::claim` and a game that runs are the whole process's.
static ONE: Mutex<()> = Mutex::new(());

/// A collection that has a picture for every game, and counts what it is asked. `card_out`: at that download the artwork's
/// card is pulled out, and no picture can be kept from then on.
#[derive(Default)]
struct Collection {
    asked: RefCell<usize>,
    downloads: RefCell<usize>,
    card_out: Option<(usize, PathBuf)>,
}

impl Remote for Collection {
    fn index(&self, _: &str, _: Kind) -> Vec<String> {
        *self.asked.borrow_mut() += 1;
        (0..20).map(|n| format!("Game {n:04}")).collect()
    }
    fn download(&self, _: &str, _: Kind, _: &str, dest: &Path) -> Fetched {
        *self.asked.borrow_mut() += 1;
        *self.downloads.borrow_mut() += 1;
        if let Some((at, card)) = self.card_out.as_ref().filter(|(at, _)| *at <= *self.downloads.borrow()) {
            if *at == *self.downloads.borrow() {
                std::fs::remove_dir_all(card).unwrap();
            }
            // As the real one: a picture that can't be kept is no picture.
            return Fetched::Failed;
        }
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(dest, b"png").unwrap();
        Fetched::Got
    }
    fn available(&self, _: &str, _: Kind, _: &str, _: &Path) -> bool {
        true
    }
}

fn games(data: &Path, n: usize) -> Vec<(String, PathBuf)> {
    (0..n).map(|n| ("gba".to_string(), data.join(format!("roms/Game {n:04}.gba")))).collect()
}

/// One run over `games`, box art only: its news, whether the claim was free when the end was told, how often the collection
/// was asked, and what follows. `during` runs when a game's own box art is asked for.
fn run(data: &Path, games: &[(String, PathBuf)], during: &dyn Fn()) -> (Vec<Event>, bool, usize, Next) {
    let mut auto = AutoCovers::default();
    let candidates = auto.candidates(games.to_vec(), false);
    let stop = auto.begin_scan();
    let (news, free, remote) = (RefCell::new(Vec::new()), AtomicBool::new(false), Collection::default());
    let send = |e: Event| {
        if matches!(e, Event::Done(_)) {
            // As ScreenScraper's run does when it hears of the end.
            free.store(covers::claim().is_some(), Ordering::Relaxed);
        }
        news.borrow_mut().push(e);
    };
    let own = |_: &str, _: &Path| {
        during();
        false
    };
    auto_covers::run(&remote, data, &candidates, &own, &stop, &send);
    let mut news = news.into_inner();
    let Some(Event::Done(ended)) = news.pop() else { panic!("the end comes last: {news:?}") };
    let looked_up = match &ended {
        Ended::Ran { looked_up, .. } => looked_up.len(),
        _ => 0,
    };
    let next = auto.ended(ended, false);
    assert_eq!(auto.candidates(games.to_vec(), false).len(), games.len() - looked_up, "only games it looked up are done with");
    let asked = *remote.asked.borrow();
    (news, free.into_inner(), asked, next)
}

#[test]
fn a_library_with_all_its_covers_goes_straight_on_to_screenscraper() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let games = games(dir.path(), 20);
    let (news, free, asked, next) = run(dir.path(), &games, &|| {});
    assert!(matches!(news[0], Event::Started { covers: 20, pictures: 0 }), "{news:?}");
    assert!(asked > 0 && free && next == Next::ScreenScraper);
    // The second run finds them all on the card.
    let (news, free, asked, next) = run(dir.path(), &games, &|| {});
    assert!(news.is_empty(), "nothing to tell: {news:?}");
    assert_eq!(asked, 0);
    assert!(free, "ScreenScraper's run needs the claim when it hears of the end");
    assert_eq!(next, Next::ScreenScraper);
}

#[test]
fn artwork_on_a_card_that_is_out_starts_no_download_at_all() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let card = dir.path().join("card");
    media_place::use_card(dir.path(), &card);
    let (news, free, asked, next) = run(dir.path(), &games(dir.path(), 20), &|| {});
    assert!(news.is_empty() && free && asked == 0, "{news:?}, asked {asked} times");
    assert_eq!(next, Next::Nothing, "ScreenScraper's pictures would go to the same card");
    // Pulled out while it is looked through: its pictures only look missing.
    std::fs::create_dir(&card).unwrap();
    media_place::recheck(dir.path());
    let (news, _, asked, next) = run(dir.path(), &games(dir.path(), 20), &|| {
        let _ = std::fs::remove_dir_all(&card);
        media_place::recheck(dir.path());
    });
    assert!(news.is_empty() && asked == 0, "{news:?}, asked {asked} times");
    assert_eq!(next, Next::Nothing);
    media_place::use_internal(dir.path());
}

/// Out in the middle of the download: a game whose picture could not be kept counted as looked up, and got none until the
/// next start.
#[test]
fn a_card_pulled_out_during_the_download_leaves_the_rest_to_do() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    // The third game's box art; the second game's title screen (three downloads a game, box art first).
    for (pictures, at, covers_done, pictures_done) in [(false, 3, 2, 0), (true, 20 + 4, 20, 1)] {
        let dir = tempfile::tempdir().unwrap();
        let card = dir.path().join("card");
        std::fs::create_dir(&card).unwrap();
        media_place::use_card(dir.path(), &card);
        let games = games(dir.path(), 20);
        let mut auto = AutoCovers::default();
        let candidates = auto.candidates(games.clone(), pictures);
        let stop = auto.begin_scan();
        let (end, remote) = (RefCell::new(None), Collection { card_out: Some((at, card.clone())), ..Default::default() });
        auto_covers::run(&remote, dir.path(), &candidates, &|_, _| false, &stop, &|e| if let Event::Done(ended) = e { *end.borrow_mut() = Some(ended) });
        let ended = end.into_inner().unwrap();
        let Ended::Ran { looked_up, pictures_looked_up, stopped, card_out, unreachable, .. } = &ended else { panic!("{ended:?}") };
        assert_eq!((looked_up.len(), pictures_looked_up.len()), (covers_done, pictures_done), "{ended:?}");
        assert!(*stopped && *card_out && !unreachable, "{ended:?}");
        assert_eq!(*remote.downloads.borrow(), at, "nothing more is asked for");
        assert_eq!(auto.ended(ended, false), Next::Resume);
        assert!(auto.resume_due());
        let left = auto.candidates(games, pictures);
        assert_eq!(left.iter().filter(|c| c.cover).count(), 20 - covers_done);
        assert_eq!(left.iter().filter(|c| c.pictures).count(), if pictures { 20 - pictures_done } else { 0 });
        media_place::use_internal(dir.path());
    }
}

/// The card is looked through for seconds with nothing to see on the shelf: Download and Look up artwork again did nothing
/// meanwhile.
#[test]
fn a_download_the_player_starts_goes_before_the_look_through_the_card() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let games = games(dir.path(), 20);
    let players = RefCell::new(None);
    let (news, _, asked, next) = run(dir.path(), &games, &|| {
        players.borrow_mut().get_or_insert_with(|| covers::claim().expect("free while the card is looked through"));
    });
    assert!(covers::busy(), "the player's download goes on");
    assert!(news.is_empty() && asked == 0, "{news:?}, asked {asked} times");
    assert_eq!(next, Next::Nothing);
    drop(players);
    let (_, free, asked, next) = run(dir.path(), &games, &|| {});
    assert!(asked > 0 && free && next == Next::ScreenScraper);
}

#[test]
fn a_game_that_starts_ends_the_look_through_thousands_of_games() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let looked = RefCell::new(0);
    let (news, free, asked, next) = run(dir.path(), &games(dir.path(), 6514), &|| {
        *looked.borrow_mut() += 1;
        if *looked.borrow() == 50 {
            covers::set_game_on(true);
        }
    });
    covers::set_game_on(false);
    assert_eq!(*looked.borrow(), 50, "not one game more");
    assert!(news.is_empty() && free && asked == 0, "{news:?}, asked {asked} times");
    assert_eq!(next, Next::Resume);
}

struct Killed(Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// pocket-ui under its test driver, online, with one Game Boy shelf whose covers' `.missing` list is a named pipe.
struct Ui {
    tmp: PathBuf,
    child: Killed,
    _compositor: Option<Killed>,
    _dir: tempfile::TempDir,
}

impl Ui {
    fn start() -> Ui {
        let dir = tempfile::Builder::new().prefix("pocketui-slow-card-").tempdir().unwrap();
        let tmp = dir.path().to_path_buf();
        let (roms, data, bin) = (tmp.join("gb"), tmp.join("data"), tmp.join("bin"));
        for d in [&roms, &data.join("covers/gb"), &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        for n in 0..300 {
            std::fs::write(roms.join(format!("Game {n:04}.gb")), "x").unwrap();
        }
        std::fs::write(
            tmp.join("es_systems.cfg"),
            format!("<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>{}</path><extension>.gb</extension><command>true</command></system></systemList>", roms.display()),
        )
        .unwrap();
        std::fs::write(data.join("settings.json"), r#"{"onboarded":true,"seen_version":"9.9.9","theme":"shelf","motion":"off"}"#).unwrap();
        assert!(Command::new("mkfifo").arg(data.join("covers/gb/.missing")).status().unwrap().success());
        // Online, and no server answers.
        executable::publish(&bin.join("ip"), "#!/bin/sh\necho '3: wlan0    inet 192.0.2.5/24 brd 192.0.2.255 scope global wlan0'\n").unwrap();
        executable::publish(&bin.join("curl"), "#!/bin/sh\nexit 7\n").unwrap();
        // A game that runs until the test ends it (two minutes at most).
        executable::publish(&tmp.join("run-game"), "#!/bin/sh\necho started >> \"$0.started\"\ni=0\nwhile [ ! -e \"$0.end\" ] && [ $i -lt 2400 ]; do sleep 0.05; i=$((i+1)); done\nrm -f \"$0.end\"\n").unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-ui"));
        let mut compositor = None;
        if std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty()) {
            let socket = tmp.join("wl");
            compositor = Some(Killed(Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3")));
            test_clock::wait_for(|| socket.exists(), Duration::from_secs(2), "Wayland stub listening");
            cmd.env("WAYLAND_DISPLAY", &socket);
        }
        let log = std::fs::File::create(tmp.join("ui.log")).unwrap();
        cmd.args(["--test-driver", tmp.to_str().unwrap()])
            .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))
            .env("POCKETUI_MOCK", "1")
            .env("POCKETUI_LANG", "en")
            .env("POCKETUI_VISIBLE_TEXT", tmp.join("frame.txt"))
            .env("POCKETUI_DATA", &data)
            .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg"))
            .env("POCKETUI_SUSPEND_CMD", "false")
            .env("POCKETUI_POWEROFF_CMD", "false")
            .env("POCKETUI_NO_AUTOSUSPEND", "1")
            .env("POCKETUI_NO_HISTORY", "1")
            .env_remove("SWAYSOCK")
            .stdout(log.try_clone().unwrap())
            .stderr(log);
        unsafe {
            cmd.pre_exec(|| if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) });
        }
        let child = Killed(cmd.spawn().unwrap());
        let mut ui = Ui { tmp, child, _compositor: compositor, _dir: dir };
        ui.wait("the UI starts", |ui| ui.tmp.join("ui.in").exists());
        ui
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.tmp.join("ui.log")).unwrap_or_default()
    }

    fn wait(&mut self, what: &str, mut done: impl FnMut(&mut Ui) -> bool) {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(30));
        while !done(self) {
            if let Some(status) = self.child.0.try_wait().unwrap() {
                panic!("{what}: the UI ended ({status}):\n{}", self.log());
            }
            assert!(Instant::now() < until, "{what}: never happened. UI log:\n{}", self.log());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Opens a named pipe the other side already reads, without waiting for it.
    fn pipe(&self, path: &str) -> Option<std::fs::File> {
        std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(self.tmp.join(path)).ok()
    }

    fn send(&mut self, command: &str) {
        let mut pipe = None;
        self.wait("the UI takes commands", |ui| {
            pipe = ui.pipe("ui.in");
            pipe.is_some()
        });
        writeln!(pipe.unwrap(), "{command}").unwrap();
    }

    /// The words of a frame painted from now on.
    fn frame(&mut self, what: &str) -> String {
        let png = self.tmp.join("frame.png");
        let _ = std::fs::remove_file(&png);
        self.send("frame");
        self.wait(what, |_| std::fs::read(&png).is_ok_and(|b| b.ends_with(b"IEND\xae\x42\x60\x82")));
        std::fs::read_to_string(self.tmp.join("frame.txt")).unwrap()
    }

    /// A until the `nth` game runs.
    fn play(&mut self, nth: usize) {
        self.send("a");
        self.wait("the game starts", |ui| {
            ui.frame("the start is painted");
            std::fs::read_to_string(ui.tmp.join("run-game.started")).is_ok_and(|s| s.lines().count() == nth)
        });
    }

    fn end_game(&mut self) {
        std::fs::write(self.tmp.join("run-game.end"), "").unwrap();
    }

    /// Somebody reads the covers' `.missing` list, and gets no answer for as long as the pipe is kept.
    fn card_asked(&mut self) -> std::fs::File {
        let mut pipe = None;
        self.wait("the card is asked for the covers", |ui| {
            pipe = ui.pipe("data/covers/gb/.missing");
            pipe.is_some()
        });
        pipe.unwrap()
    }
}

#[test]
fn the_shelf_answers_after_a_game_while_a_slow_card_is_asked_for_its_covers() {
    let mut ui = Ui::start();
    // The card's own game lists are read first: the covers wait for them.
    ui.send("page rescan");
    ui.wait("Home is there", |ui| ui.frame("the first frame").contains("Game Boy"));
    ui.send("a");
    ui.wait("the shelf is open", |ui| ui.frame("the shelf").contains("Game 0000"));
    ui.play(1);
    ui.end_game();
    let card = ui.card_asked();
    // The card doesn't answer, and the shelf goes on: another game is selected, and starts.
    ui.send("down");
    ui.wait("the shelf moves", |ui| ui.frame("a frame while the card is asked").contains("Game 0001"));
    ui.play(2);
    drop(card);
    ui.wait("the game stops the look", |ui| ui.log().contains("covers: stopped for a game before the card was looked through"));
    // After that game it goes on, and this time the card answers.
    ui.end_game();
    let mut card = ui.card_asked();
    card.write_all(b"Game 0000\n").unwrap();
    drop(card);
    ui.wait("the look is through", |ui| ui.log().contains("covers: 299 without a cover, 300 without pictures"));
}
