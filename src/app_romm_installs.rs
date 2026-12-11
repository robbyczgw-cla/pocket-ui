//! Part of the pocket-ui binary: the App's side of `pocket_ui::romm_installs`, installs sent from RomM's web page
//! (docs/ROMM.md "Install from RomM"). A quiet tick asks whether a pass may run (paired by QR code, online, no game, no
//! update, not in Kids Mode); the pass runs on a thread; a game that lands is read onto the shelf with a line there. A
//! game's start stops a download under way (its part waits for the next pass).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use pocket_ui::romm::Catalog;
use pocket_ui::romm_installs::{self, Now, Pass};

use super::app_romm::RommNews;
use super::{App, UserEvent};

/// The first question after the start (after the shelf and the list's own read are under way).
const FIRST_ASK: Duration = Duration::from_secs(30);
/// Between two questions while nothing happens: under RomM's 90 s, so its page shows this Pocket as online.
const ASK_EVERY: Duration = Duration::from_secs(50);
/// The next question when more requests wait, or right after a pairing.
const ASK_SOON: Duration = Duration::from_secs(3);

/// News for the App.
#[derive(Debug)]
pub(crate) enum News {
    /// Time to ask, if all is quiet.
    Tick,
    /// A pass ended.
    Passed(Box<Pass>),
}

/// The ticker runs once per program.
static TICKING: AtomicBool = AtomicBool::new(false);

fn send(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, n: News) {
    let _ = proxy.send_event(UserEvent::Romm(RommNews::Installs(n)));
}

fn tick_in(proxy: &winit::event_loop::EventLoopProxy<UserEvent>, after: Duration) {
    let proxy = proxy.clone();
    let _ = std::thread::Builder::new().name("romm-install-soon".into()).spawn(move || {
        std::thread::sleep(after);
        send(&proxy, News::Tick);
    });
}

impl App {
    /// After the first frame: the ticker (one sleeping thread; each tick only looks at what is in memory).
    pub(crate) fn romm_installs_start(&mut self) {
        if TICKING.swap(true, Ordering::AcqRel) {
            return;
        }
        let proxy = self.proxy.clone();
        let _ = std::thread::Builder::new().name("romm-installs".into()).spawn(move || {
            std::thread::sleep(FIRST_ASK);
            loop {
                send(&proxy, News::Tick);
                std::thread::sleep(ASK_EVERY);
            }
        });
    }

    /// A new pairing: RomM's record of this Pocket is checked again, in a moment.
    pub(crate) fn romm_installs_paired(&mut self) {
        self.romm.get_mut().installs.paired();
        tick_in(&self.proxy, ASK_SOON);
    }

    /// A game starts: an install's download under way stops.
    pub(crate) fn romm_installs_pause(&self) {
        if let Some(r) = self.romm.loaded() {
            r.installs.game_starts();
        }
    }

    fn romm_installs_now(&self) -> Now {
        let r = self.romm.loaded();
        let paired = r.is_some_and(|r| r.token.is_some() && r.account.as_ref().is_some_and(|a| a.device_id.is_some()));
        Now {
            paired,
            online: pocket_ui::status_corner::status().wifi || pocket_ui::device::android_profile(),
            game: self.running.is_some() || self.pending_launch.is_some() || r.is_some_and(|r| r.fetch.is_some()),
            update: self.updates.is_busy(),
            kids: self.kids_live(),
            read_only: pocket_ui::device::darkos_port(),
        }
    }

    /// No redraw: a tick changes nothing on screen, and a pass's end only through the shelf's line or read.
    pub(crate) fn romm_installs_news(&mut self, n: News) {
        match n {
            News::Tick => self.romm_installs_tick(),
            News::Passed(pass) => self.romm_installs_passed(*pass),
        }
    }

    fn romm_installs_tick(&mut self) {
        if self.romm.loaded().is_none() {
            return;
        }
        let now = self.romm_installs_now();
        let r = self.romm.get_mut();
        let (Some(account), Some(token)) = (r.account.clone(), r.token.clone()) else { return };
        let Some(device_id) = account.device_id.clone() else { return };
        let Some((mut job, progress)) = r.installs.begin(&now, &account.server, &token, &device_id, r.catalog.clone()) else { return };
        let (proxy, es) = (self.proxy.clone(), self.es_systems.clone());
        let started = std::thread::Builder::new().name("romm-install".into()).spawn(move || {
            job.systems = pocket_ui::library::all_systems(&es).unwrap_or_default();
            let net = pocket_ui::romm_net::system();
            let pass = romm_installs::pass(&*net, &job, &progress);
            send(&proxy, News::Passed(Box::new(pass)));
        });
        if started.is_err() {
            let _ = self.romm.get_mut().installs.ended(Pass { advertised: false, step: romm_installs::Step::Nothing });
        }
    }

    fn romm_installs_passed(&mut self, pass: Pass) {
        let after = self.romm.get_mut().installs.ended(pass);
        if let Some(landed) = after.landed {
            // RomM's file for the save sync, as a start's download notes it (`RommFetch::run`).
            let cat = Catalog { md5s: [(landed.entry.id, landed.md5s.clone())].into_iter().collect(), ..Catalog::default() };
            let files = super::app_romm::game_files(&cat, &landed.entry, &landed.path);
            let (data, id) = (self.data_dir.clone(), landed.entry.id);
            let _ = std::thread::Builder::new().name("romm-note".into()).spawn(move || {
                pocket_ui::romm_saves::note_romms_file(&data, id, &files);
            });
            // On the shelf now; a game the list didn't have yet gets RomM's name and saves with the list's next read.
            self.romm_news(RommNews::Rescan);
            // Its console's BIOS files, as after a start's first download.
            self.romm_bios_after_install(&landed.entry.system);
            if !landed.listed {
                self.romm_refresh(false);
            }
        }
        if let Some(line) = after.line {
            if self.running.is_none() && self.pending_launch.is_none() {
                self.romm_notice(line);
                self.request_redraw();
            } else {
                self.romm_line_later(line);
            }
        }
        if after.soon {
            tick_in(&self.proxy, ASK_SOON);
        }
    }
}
