//! Settings → Games → RomM: the state of the page and what a press on it asks for. The App turns an [`Action`] into work on
//! a thread (`app_romm.rs`) and reports back with an [`Event`]; painting is in the binary. Nothing here touches the network
//! or a file, so every path is a plain test.
//!
//! Not paired: the server's address (typed once with the gamepad keyboard), **Pair with QR code** (RomM's device flow: the
//! code and its QR code on screen, approved on the phone) and **Pair with a code** (RomM 4.8 and newer: the 8 digits of a
//! Client API Token's pairing). Paired: the address, **Refresh the games**, **Show games** and **Box art for** (all, or
//! downloaded games only, `romm_shelf`), **Box art from RomM first** (RomM's covers before the other sources, off until
//! switched on, `romm::covers_first`), **Delete art** of games not on the card (while Box art is for downloaded games
//! and there is some; asks once more with the size), **Sync saves** (`romm_saves`: on, off, or "Pair again" for a
//! pairing that may only read), **Sync Continue states** (`romm_states`: on or off on its own, the in-game saves sync
//! either way), **Download BIOS files** (`romm_bios`: the BIOS files RomM has that this Pocket lacks, or
//! "Pair again" for a pairing RomM refused them) and **Unpair** (asks once more; downloaded games stay on the card).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::keyboard::{Keyboard, Outcome};
use crate::pad::Button;
use crate::romm::{Account, Failure, Pairing};
use crate::romm_saves::choice::{Choice, Resolved, Seen};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The server's address: A types it (a new one while paired pairs with that one).
    Server,
    PairQr,
    PairCode,
    Refresh,
    /// All of RomM's games on the shelf, or only the downloaded ones.
    ShowGames,
    /// Box art and pictures for all games, or for downloaded games only.
    ArtFor,
    /// Box art from RomM first: RomM's covers before the libretro collection's and ScreenScraper's (`romm::covers_first`).
    ArtFirst,
    /// Deletes the art of games not on the card (asks once more, with the size).
    FreeArt,
    /// RomM save sync: A switches it (a pairing that may only read pairs again by QR code).
    SyncSaves,
    /// RomM Continue sync (`romm_states`): A switches it, apart from the in-game saves.
    SyncStates,
    /// Downloads RomM's BIOS files this Pocket doesn't have (a pairing RomM refused them pairs again by QR code).
    Bios,
    Unpair,
}

const UNPAIRED: [Row; 3] = [Row::Server, Row::PairQr, Row::PairCode];
const PAIRED: [Row; 9] = [Row::Server, Row::Refresh, Row::ShowGames, Row::ArtFor, Row::ArtFirst, Row::SyncSaves, Row::SyncStates, Row::Bios, Row::Unpair];
const PAIRED_FREE: [Row; 10] =
    [Row::Server, Row::Refresh, Row::ShowGames, Row::ArtFor, Row::ArtFirst, Row::FreeArt, Row::SyncSaves, Row::SyncStates, Row::Bios, Row::Unpair];

/// What the RomM games take on the card, counted on a thread when the page opens (`romm_shelf`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sizes {
    /// RomM's games that are on the card.
    pub on_card: usize,
    /// Pictures of games not on the card that Delete art would remove, and their bytes.
    pub art_files: usize,
    pub art_bytes: u64,
    /// The games those pictures are of.
    pub art_games: usize,
}

/// What the page shows of save sync (`romm_saves::Book`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saves {
    /// The switch (as `romm_saves::enabled` reads it, before the pairing's say).
    pub on: bool,
    /// Saves that changed here and wait to go up.
    pub waiting: usize,
    /// When a sync last reached RomM (0: never).
    pub synced_at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Typing {
    Server,
    Code,
}

/// What the keyboard is for once it's done: pair straight on after the address was typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Then {
    Nothing,
    PairQr,
    PairCode,
}

pub enum View {
    List,
    /// RomM's device flow is under way: its code and address once RomM gave them.
    Pairing { code: Option<Pairing> },
    Keyboard(Typing, Keyboard, Then),
}

/// How the list looks, for the status under the rows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub games: usize,
    pub systems: usize,
    pub skipped: usize,
    /// When it was read (seconds since 1970).
    pub fetched: u64,
    pub cut: bool,
}

impl Summary {
    pub fn of(cat: &crate::romm::Catalog) -> Summary {
        Summary { games: cat.games.len(), systems: cat.systems(), skipped: cat.skipped, fetched: cat.fetched, cut: cat.cut }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Nothing,
    Close,
    /// Keep the address typed (before it is paired).
    SaveServer(String),
    StartPairing { server: String },
    ExchangeCode { server: String, code: String },
    Refresh,
    /// The Sync saves switch, set to this.
    SetSaves(bool),
    /// The Sync Continue states switch, set to this (settings.json, `settings::romm_states`).
    SetStates(bool),
    /// Show games, Box art for or Box art from RomM first changed: keep these.
    SetShelf(crate::romm_shelf::Prefs),
    /// Delete art confirmed.
    FreeArt,
    /// Download BIOS files: the ones RomM has that this Pocket doesn't.
    FetchBios,
    Unpair,
}

/// News for the page from its threads.
#[derive(Debug)]
pub enum Event {
    /// RomM's code for the QR screen, or why there is none.
    Code(Result<Pairing, Failure>),
    /// Paired with this account (or why not).
    Paired(Result<Account, Failure>),
    /// The list was read.
    Listed(Result<Summary, Failure>),
    /// Counted what the RomM games take (`Sizes`).
    Sizes(Sizes),
    /// Box art for was decided by the size of a new pairing's list (`romm_shelf::Prefs::decide`).
    Shelf(crate::romm_shelf::Prefs),
    /// Delete art is done: what it freed.
    Freed(u64),
    /// Download BIOS files: files done of all.
    BiosWorking(usize, usize),
    /// Download BIOS files ended.
    Bios(Result<crate::romm_bios::Report, Failure>),
}

/// What the page shows of Download BIOS files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bios {
    /// RomM refused this pairing its BIOS files (`romm_bios::State::refused`): the row pairs again.
    pub refused: bool,
    /// Files done of all while it runs.
    pub working: Option<(usize, usize)>,
    /// What the last run did, said in the status.
    pub lines: Vec<String>,
}

/// Show games' line on this page and under Quick settings' RomM games row: Downloaded, and All.
pub const SHOW_DOWNLOADED_LINE: &str = "Only games on this Pocket are on the shelf. All shows every RomM game.";
pub const SHOW_ALL_LINE: &str = "Every RomM game is on the shelf and downloads when you start it.";

pub struct RommPage {
    pub sel: usize,
    pub view: View,
    pub account: Option<Account>,
    /// The address typed before pairing (normalized).
    pub server: Option<String>,
    pub summary: Option<Summary>,
    /// "Reading the list" while a thread works.
    pub busy: Option<&'static str>,
    pub error: Option<String>,
    /// The first press on Unpair asks; the second does it.
    pub confirm_unpair: bool,
    /// Ends the pairing's questions when set; a new one for each pairing.
    pub cancel: Arc<AtomicBool>,
    pub saves: Saves,
    /// Sync Continue states (`settings::romm_states`): On unless switched off.
    pub states_on: bool,
    /// Paired a moment ago on this page: the status names save sync once.
    pub just_paired: bool,
    /// Show games and Box art for (`romm_shelf`).
    pub shelf: crate::romm_shelf::Prefs,
    /// What the RomM games take, once counted.
    pub sizes: Option<Sizes>,
    /// The first press on Delete art asks (with the size); the second does it, B keeps them.
    pub confirm_free: bool,
    /// What the last Delete art freed, said once in the status.
    pub freed: Option<u64>,
    /// Download BIOS files.
    pub bios: Bios,
}

impl RommPage {
    pub fn new(account: Option<Account>, server: Option<String>, summary: Option<Summary>) -> RommPage {
        let server = server.or_else(|| account.as_ref().map(|a| a.server.clone()));
        RommPage {
            sel: 0,
            view: View::List,
            account,
            server,
            summary,
            busy: None,
            error: None,
            confirm_unpair: false,
            cancel: Arc::new(AtomicBool::new(false)),
            saves: Saves { on: true, ..Saves::default() },
            states_on: true,
            just_paired: false,
            shelf: crate::romm_shelf::Prefs::default(),
            sizes: None,
            confirm_free: false,
            freed: None,
            bios: Bios::default(),
        }
    }

    pub fn rows(&self) -> &'static [Row] {
        match &self.account {
            None => &UNPAIRED,
            Some(_) if self.offers_free() => &PAIRED_FREE,
            Some(_) => &PAIRED,
        }
    }

    /// Delete art is offered: Box art is for downloaded games and games not on the card have some.
    pub fn offers_free(&self) -> bool {
        self.shelf.art_downloaded_only() && self.sizes.is_some_and(|s| s.art_files > 0)
    }

    pub fn row(&self) -> Row {
        let rows = self.rows();
        rows[self.sel.min(rows.len() - 1)]
    }

    pub fn paired(&self) -> bool {
        self.account.is_some()
    }

    /// The pairing lets this Pocket keep its saves on RomM.
    pub fn may_sync_saves(&self) -> bool {
        self.account.as_ref().is_some_and(|a| a.saves)
    }

    pub fn label(&self, row: Row) -> &'static str {
        match row {
            Row::Server => "Server",
            Row::PairQr => "Pair with QR code",
            Row::PairCode => "Pair with a code",
            Row::Refresh => "Refresh the games",
            Row::ShowGames => "Show games",
            Row::ArtFor => "Box art for",
            Row::ArtFirst => "Box art from RomM first",
            Row::FreeArt if self.confirm_free => "Press A again to delete",
            Row::FreeArt => "Delete art of other games",
            Row::SyncSaves => "Sync saves",
            Row::SyncStates => "Sync Continue states",
            Row::Bios => "Download BIOS files",
            Row::Unpair if self.confirm_unpair => "Press A again to unpair",
            Row::Unpair => "Unpair",
        }
    }

    pub fn value(&self, row: Row) -> String {
        match row {
            Row::Server => self.server.as_deref().map(crate::romm::shown_server).map(str::to_string).unwrap_or_else(|| "Not set".into()),
            Row::Refresh => self.summary.as_ref().map(|s| games_line(s.games)).unwrap_or_default(),
            Row::ShowGames => match (self.shelf.games_downloaded_only(), self.sizes, &self.summary) {
                (true, Some(z), _) => format!("Downloaded ({})", z.on_card),
                (true, None, _) => "Downloaded".into(),
                (false, _, Some(s)) => format!("All ({})", s.games),
                (false, _, None) => "All".into(),
            },
            Row::ArtFor if self.shelf.art_downloaded_only() => "Downloaded games".into(),
            Row::ArtFor => "All games".into(),
            Row::ArtFirst => if self.shelf.romm_first { "On" } else { "Off" }.into(),
            Row::FreeArt => self.sizes.map(|z| crate::storage::size_localized(z.art_bytes)).unwrap_or_default(),
            Row::SyncSaves if !self.may_sync_saves() => "Pair again".into(),
            Row::SyncSaves => if self.saves.on { "On" } else { "Off" }.into(),
            Row::SyncStates => if self.states_on { "On" } else { "Off" }.into(),
            Row::Bios if self.bios.refused => "Pair again".into(),
            Row::Bios => self.bios.working.map(|(done, all)| format!("{done} / {all}")).unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// The line under the rows for the selected row.
    pub fn describe(&self, row: Row) -> &'static str {
        match row {
            Row::Server => "Your RomM server's address, as you open it in a browser, e.g. 192.0.2.10:8080.",
            Row::PairQr => "Shows a QR code to scan on your phone, sign in to RomM and approve this Pocket (RomM 5.0+).",
            Row::PairCode => "In RomM: your profile › Client API Tokens › Pair. Type the 8-digit code it shows.",
            Row::Refresh => "Read the list of games on the server again.",
            Row::ShowGames if self.shelf.games_downloaded_only() => SHOW_DOWNLOADED_LINE,
            Row::ShowGames => SHOW_ALL_LINE,
            Row::ArtFor if self.shelf.art_downloaded_only() => "Box art comes only for games on this Pocket.",
            Row::ArtFor => "Box art for every RomM game. Takes SD card space.",
            Row::ArtFirst if self.shelf.romm_first => "Your RomM covers come first, then the usual sources.",
            Row::ArtFirst => "Off: box art from the usual sources first.",
            Row::FreeArt => "Deletes pictures of RomM games not on this Pocket.",
            Row::SyncSaves if !self.may_sync_saves() => "Pair again by QR code to sync saves (RomM 5.0 and newer).",
            Row::SyncSaves if !self.saves.on => "Off: your saves stay on this Pocket.",
            Row::SyncSaves => "Saves of RomM games sync with every Pocket paired with it.",
            // Continue states go with the in-game save they were played with: nothing of them syncs without Sync saves.
            Row::SyncStates if !self.may_sync_saves() || !self.saves.on => "Works only while Sync saves is on.",
            Row::SyncStates if !self.states_on => "Off: only in-game saves sync.",
            Row::SyncStates => "Syncs pocket-ui Continue states for the same core only.",
            Row::Bios if self.bios.refused => "Pair again by QR code to download BIOS files (RomM 5.0 and newer).",
            Row::Bios => "Gets missing BIOS files from RomM. Files already here are never replaced.",
            Row::Unpair => "Unlinks this server. Games already downloaded stay on your SD card.",
        }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> Action {
        let typed = match &mut self.view {
            View::Keyboard(typing, kb, then) => Some((*typing, *then, kb.press(b))),
            _ => None,
        };
        if let Some((typing, then, outcome)) = typed {
            return match outcome {
                Outcome::Editing => Action::Nothing,
                Outcome::Cancelled => {
                    self.view = View::List;
                    Action::Nothing
                }
                Outcome::Done(text) => self.typed(typing, then, &text),
            };
        }
        if matches!(self.view, View::Pairing { .. }) {
            if b == cancel {
                self.cancel.store(true, Ordering::Relaxed);
                self.view = View::List;
                self.busy = None;
            }
            return Action::Nothing;
        }
        let n = self.rows().len();
        if self.confirm_free && b == cancel {
            self.confirm_free = false;
            return Action::Nothing;
        }
        if b != confirm {
            self.confirm_unpair = false;
            self.confirm_free = false;
        }
        if b == Button::Up {
            self.sel = (self.sel + n - 1) % n;
        } else if b == Button::Down {
            self.sel = (self.sel + 1) % n;
        } else if b == cancel {
            self.cancel.store(true, Ordering::Relaxed);
            return Action::Close;
        } else if b == confirm {
            return self.activate();
        }
        Action::Nothing
    }

    fn keyboard(&mut self, typing: Typing, then: Then) {
        let text = match typing {
            Typing::Server => self.server.as_deref().map(crate::romm::shown_server).unwrap_or_default().to_string(),
            Typing::Code => String::new(),
        };
        self.view = View::Keyboard(typing, Keyboard { text, ..Default::default() }, then);
    }

    fn activate(&mut self) -> Action {
        if self.busy.is_some() {
            return Action::Nothing;
        }
        self.error = None;
        match self.row() {
            Row::Server => {
                self.keyboard(Typing::Server, Then::Nothing);
                Action::Nothing
            }
            Row::PairQr => match self.server.clone() {
                Some(server) => self.start_pairing(server),
                None => {
                    self.keyboard(Typing::Server, Then::PairQr);
                    Action::Nothing
                }
            },
            Row::PairCode => {
                if self.server.is_some() {
                    self.keyboard(Typing::Code, Then::Nothing);
                } else {
                    self.keyboard(Typing::Server, Then::PairCode);
                }
                Action::Nothing
            }
            Row::Refresh => {
                self.busy = Some("Reading the list of games");
                Action::Refresh
            }
            Row::SyncSaves => match self.server.clone().filter(|_| !self.may_sync_saves()) {
                // A pairing that may only read: pair again by QR code, which asks RomM for saves too.
                Some(server) => self.start_pairing(server),
                None => {
                    self.saves.on = !self.saves.on;
                    Action::SetSaves(self.saves.on)
                }
            },
            Row::SyncStates => {
                self.states_on = !self.states_on;
                Action::SetStates(self.states_on)
            }
            Row::Bios => match self.server.clone().filter(|_| self.bios.refused) {
                // RomM refused this pairing its BIOS files: pair again by QR code, which asks for them.
                Some(server) => self.start_pairing(server),
                None => {
                    self.bios.lines.clear();
                    self.bios.working = Some((0, 0));
                    self.busy = Some("Downloading BIOS files");
                    Action::FetchBios
                }
            },
            Row::ShowGames => {
                self.shelf.games = match self.shelf.games {
                    crate::romm_shelf::Games::All => crate::romm_shelf::Games::Downloaded,
                    crate::romm_shelf::Games::Downloaded => crate::romm_shelf::Games::All,
                };
                Action::SetShelf(self.shelf)
            }
            Row::ArtFirst => {
                self.shelf.romm_first = !self.shelf.romm_first;
                Action::SetShelf(self.shelf)
            }
            Row::ArtFor => {
                self.shelf.art = if self.shelf.art_downloaded_only() { crate::romm_shelf::Art::All } else { crate::romm_shelf::Art::Downloaded };
                self.shelf.art_by_size = false;
                // The size of what Delete art would remove is counted again (`App::romm_count`).
                self.sizes = None;
                Action::SetShelf(self.shelf)
            }
            Row::FreeArt => {
                if !self.confirm_free {
                    self.confirm_free = true;
                    return Action::Nothing;
                }
                self.confirm_free = false;
                self.busy = Some("Deleting pictures");
                Action::FreeArt
            }
            Row::Unpair => {
                if !self.confirm_unpair {
                    self.confirm_unpair = true;
                    return Action::Nothing;
                }
                self.confirm_unpair = false;
                self.account = None;
                self.summary = None;
                self.sel = 0;
                Action::Unpair
            }
        }
    }

    fn start_pairing(&mut self, server: String) -> Action {
        self.cancel = Arc::new(AtomicBool::new(false));
        self.view = View::Pairing { code: None };
        self.busy = Some("Talking to RomM");
        Action::StartPairing { server }
    }

    fn typed(&mut self, typing: Typing, then: Then, text: &str) -> Action {
        self.view = View::List;
        match typing {
            Typing::Server => {
                let server = match crate::romm::normalize_server(text) {
                    Ok(s) => s,
                    Err(why) => {
                        self.error = Some(why.into());
                        return Action::Nothing;
                    }
                };
                let changed = self.account.as_ref().is_some_and(|a| a.server != server);
                self.server = Some(server.clone());
                match then {
                    Then::PairQr => self.start_pairing(server),
                    Then::PairCode => {
                        self.keyboard(Typing::Code, Then::Nothing);
                        Action::SaveServer(server)
                    }
                    // Paired, and another address: pair with that one (the old pairing stays until the new one is approved).
                    Then::Nothing if changed => self.start_pairing(server),
                    Then::Nothing => {
                        if !self.paired() {
                            self.sel = 1;
                        }
                        Action::SaveServer(server)
                    }
                }
            }
            Typing::Code => {
                let code: String = text.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                let Some(server) = self.server.clone() else { return Action::Nothing };
                if code.len() < 6 {
                    self.error = Some(Failure::BadCode.words());
                    return Action::Nothing;
                }
                self.busy = Some("Talking to RomM");
                Action::ExchangeCode { server, code }
            }
        }
    }

    pub fn event(&mut self, e: Event) {
        match e {
            Event::Code(Ok(p)) => {
                if matches!(self.view, View::Pairing { .. }) {
                    self.view = View::Pairing { code: Some(p) };
                }
            }
            Event::Code(Err(f)) => {
                self.view = View::List;
                self.busy = None;
                if f == Failure::OldServer {
                    self.sel = self.rows().iter().position(|r| *r == Row::PairCode).unwrap_or(0);
                }
                self.error = Some(f.words());
            }
            Event::Paired(Ok(account)) => {
                self.view = View::List;
                // A new pairing starts with saves syncing when RomM allowed it, and says so once.
                self.just_paired = account.saves;
                self.saves = Saves { on: true, ..Saves::default() };
                // A new pairing is asked for the BIOS files anew.
                self.bios = Bios::default();
                self.server = Some(account.server.clone());
                self.account = Some(account);
                self.summary = None;
                self.sel = 1;
                self.busy = Some("Reading the list of games");
            }
            Event::Paired(Err(f)) => {
                // B ended the pairing already: nothing to say.
                if f == Failure::Stopped {
                    return;
                }
                self.view = View::List;
                self.busy = None;
                self.error = Some(f.words());
            }
            Event::Listed(r) => {
                self.busy = None;
                match r {
                    Ok(s) => {
                        self.summary = Some(s);
                        self.error = None;
                    }
                    Err(Failure::SignedOut) => {
                        self.error = Some(Failure::SignedOut.words());
                    }
                    Err(f) => self.error = Some(f.words()),
                }
            }
            Event::Sizes(z) => {
                let row = self.row();
                // A new count: a question asked with the old count is asked again.
                self.confirm_free = false;
                self.sizes = Some(z);
                self.keep_on(row);
            }
            Event::Shelf(prefs) => {
                let row = self.row();
                self.shelf = prefs;
                self.keep_on(row);
            }
            Event::Freed(bytes) => {
                self.busy = None;
                self.freed = Some(bytes);
                self.sizes = self.sizes.map(|z| Sizes { art_files: 0, art_bytes: 0, art_games: 0, ..z });
                let rows = PAIRED;
                self.sel = rows.iter().position(|r| *r == Row::ArtFor).unwrap_or(0);
            }
            Event::BiosWorking(done, all) => {
                if self.bios.working.is_some() {
                    self.bios.working = Some((done, all));
                }
            }
            Event::Bios(result) => {
                if self.bios.working.take().is_some() {
                    self.busy = None;
                }
                self.bios.refused = result == Err(Failure::NoAccess);
                self.bios.lines = crate::romm_bios::words(&result);
            }
        }
    }

    /// The rows changed (Delete art came or went): the selection stays on `row`, or on Box art for when it is gone.
    fn keep_on(&mut self, row: Row) {
        let rows = self.rows();
        self.sel = rows.iter().position(|r| *r == row).or_else(|| rows.iter().position(|r| *r == Row::ArtFor)).unwrap_or(0);
        if self.row() != Row::FreeArt {
            self.confirm_free = false;
        }
    }

    /// The line at the bottom for the selected row; while Delete art asks, its question with the size (it always shows,
    /// whatever room the status below the rows has).
    pub fn footer(&self) -> String {
        match self.free_question() {
            Some(_) => {
                let size = crate::storage::size_localized(self.sizes.map_or(0, |z| z.art_bytes));
                format!("Delete {size} of pictures? Press A again; B keeps them.")
            }
            None => self.describe(self.row()).to_string(),
        }
    }

    /// The question Delete art asks before it deletes: a heading with the size and what goes.
    pub fn free_question(&self) -> Option<(String, String)> {
        let z = self.sizes.filter(|_| self.confirm_free)?;
        let size = crate::storage::size_localized(z.art_bytes);
        let what = match z.art_games {
            1 => "Box art and pictures of 1 RomM game that isn't on this Pocket. They come back when you open its card. Your own covers stay.".to_string(),
            n => format!("Box art and pictures of {n} RomM games that aren't on this Pocket. They come back when you open a card. Your own covers stay."),
        };
        Some((format!("Delete {size} of pictures?"), what))
    }

    /// The status's lines of Show games and Box art for: why Box art is for downloaded games after a new pairing, and what
    /// Delete art freed.
    pub fn shelf_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.shelf.art_by_size && self.shelf.art_downloaded_only() {
            let n = self.summary.as_ref().map_or(0, |s| s.games);
            out.push(format!("Your RomM list has {n} games, so box art comes only for the ones on this Pocket. Change it under Box art for."));
        }
        if let Some(bytes) = self.freed {
            out.push(format!("Deleted {} of pictures.", crate::storage::size_localized(bytes)));
        }
        out
    }
}

/// What the status says of save sync, under the list's lines: after a pairing that syncs saves, that it does and where
/// to change it; then saves that wait, or when they last synced.
pub fn saves_lines(page: &RommPage, now: u64) -> Vec<String> {
    let mut out = Vec::new();
    if !page.may_sync_saves() || !page.saves.on {
        return out;
    }
    if page.just_paired {
        out.push("Saves sync with RomM after you play. Switch it off above anytime.".into());
    }
    match page.saves.waiting {
        0 if page.saves.synced_at > 0 => out.push(synced_line(page.saves.synced_at, now)),
        0 => {}
        1 => out.push("1 save will go to RomM with the next sync.".into()),
        n => out.push(format!("{n} saves will go to RomM with the next sync.")),
    }
    out
}

/// When a game's save sync speaks ([`saves_line`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Before the game starts: the start's note.
    Start,
    /// After it: the shelf's line.
    AfterGame,
}

/// [`saves_line`] at a game's start, in `lang`: pocket-core (and Android's player) paint the note as it comes, so it
/// goes there translated.
pub fn start_note_in(lang: crate::i18n::Lang, o: &crate::romm_saves::Outcome, game: &str, waits: bool, history: bool) -> Option<String> {
    saves_line(o, game, When::Start, false, waits, history).map(|l| crate::i18n::tr_in(lang, &l))
}

/// Start note combining the battery save sync outcome and Continue pull outcome so failed or timed-out Continue pulls
/// are surfaced honestly instead of disappearing silently.
pub fn start_note_with_continue_in(
    lang: crate::i18n::Lang,
    o: &crate::romm_saves::Outcome,
    cont_down: Option<&crate::romm_states::Down>,
    game: &str,
    waits: bool,
    history: bool,
) -> Option<String> {
    use crate::romm_states::Down;
    if matches!(cont_down, Some(Down::Came)) {
        return Some(continue_note_in(lang, game));
    }
    let save_note = start_note_in(lang, o, game, waits, history);
    let cont_failed = match cont_down {
        Some(Down::Waiting(f)) => Some(f.clone()),
        Some(Down::Failed(_) | Down::Late) => None,
        _ => return save_note,
    };
    match save_note {
        // The save's own note already says why (the same reason for both): said once.
        Some(note) if cont_failed.is_some() && same_failure(o, cont_failed.as_ref()) => Some(note),
        // Both said: a save's news never hides that its Continue didn't come.
        Some(note) => Some(format!("{note} · {}", crate::i18n::tr_in(lang, CONTINUE_DIDNT_SYNC))),
        None => {
            let line = match cont_down {
                Some(Down::Waiting(Failure::SignedOut)) => Failure::SignedOut.words(),
                Some(Down::Waiting(Failure::NoAccess)) => "Can't sync saves · Pair again in Settings › Games › RomM".into(),
                Some(Down::Waiting(_)) => "Couldn't get RomM's Continue · playing this Pocket's save".into(),
                Some(Down::Failed(_)) => "Couldn't load RomM's Continue · playing this Pocket's save".into(),
                _ => "RomM took too long · playing this Pocket's save".into(),
            };
            Some(crate::i18n::tr_in(lang, &line))
        }
    }
}

/// The short word added to a save's line when its Continue didn't sync with it.
const CONTINUE_DIDNT_SYNC: &str = "Continue couldn't sync";

/// Whether the save sync's outcome `o` failed for the very reason `f` the Continue sync did (its line says it already).
fn same_failure(o: &crate::romm_saves::Outcome, f: Option<&Failure>) -> bool {
    use crate::romm_saves::Outcome as O;
    matches!((o, f), (O::Waiting(a) | O::NotFetched(a), Some(b)) if a == b)
}

/// The one line a game's save sync says, or None when there is nothing to tell. `first`: the first save that ever synced
/// on this Pocket (said once, so the player knows saves sync now). `waits`: the save here changed and couldn't go up.
/// `history`: where this Pocket keeps a save RomM's newer one replaced (the game card's Older saves, or a backup folder).
pub fn saves_line(o: &crate::romm_saves::Outcome, game: &str, when: When, first: bool, waits: bool, history: bool) -> Option<String> {
    use crate::romm_saves::Outcome as O;
    // The game's and the other device's names keep their "Pocket" on the Brick, here and in pocket-core (`keep_name`).
    let game = crate::i18n::keep_name(game);
    let game = game.as_ref();
    Some(match o {
        O::Same => return None,
        // The first sync is named once; two saves played apart always say where the other one is.
        O::Sent | O::Fetched { .. } if first => format!("Your saves now sync with RomM · {game}"),
        O::Fetched { from: Some(d) } => format!("Save from RomM · {game} ({})", crate::i18n::keep_name(d)),
        O::Fetched { from: None } => format!("Save from RomM · {game}"),
        O::Sent if when == When::AfterGame => format!("Save sent to RomM · {game}"),
        O::Sent => return None,
        O::KeptOurs if history => format!("{game}: kept yours, RomM's is in Older saves"),
        O::KeptOurs => format!("{game}: kept yours, RomM's is in the backup folder"),
        O::KeptTheirs { .. } if history => format!("{game}: took RomM's save, yours is in Older saves"),
        O::KeptTheirs { .. } => format!("{game}: took RomM's save, yours is in the backup folder"),
        O::KeptAside if history => format!("{game}: your Continue is newer, RomM's save is in Older saves"),
        O::KeptAside => format!("{game}: your Continue is newer, RomM's save is in the backup folder"),
        O::Waiting(Failure::SignedOut) | O::NotFetched(Failure::SignedOut) => Failure::SignedOut.words(),
        O::Waiting(Failure::NoAccess) | O::NotFetched(Failure::NoAccess) => "Can't sync saves · Pair again in Settings › Games › RomM".into(),
        O::NotFetched(_) if when == When::Start => "Couldn't get RomM's newer save · playing this Pocket's save".into(),
        O::NotFetched(_) => format!("Couldn't get RomM's newer save of {game} · it comes next time"),
        // Before a start RomM was asked (online): the player is told the save here plays, whether or not one waits.
        O::Waiting(_) if when == When::Start => "Couldn't reach RomM · playing this Pocket's save".into(),
        O::Waiting(_) if !waits => return None,
        O::Waiting(_) => format!("Couldn't reach RomM · {game} goes up with the next sync"),
        O::Failed(why) if why == crate::romm_saves::TWO_SAVES => format!("{game}: two different saves · choose one on its card"),
        O::Failed(_) => format!("{game} couldn't sync · your save here stays as it is"),
        O::Late => "RomM took too long · playing this Pocket's save".into(),
    })
}

/// The start's note when the Continue came from RomM (`romm_states`), in `lang` (pocket-core paints it as it comes).
pub fn continue_note_in(lang: crate::i18n::Lang, game: &str) -> String {
    let game = crate::i18n::keep_name(game);
    crate::i18n::tr_in(lang, &format!("Continue from RomM · {game}"))
}

/// The shelf's line after a game whose Continue went to RomM (`sent`), with what its save sync did; None when the save
/// sync's own line says more (a save played apart, a first sync, a problem).
pub fn continue_line(o: &crate::romm_saves::Outcome, sent: bool, first: bool, game: &str) -> Option<String> {
    use crate::romm_saves::Outcome as O;
    if !sent || first {
        return None;
    }
    let game = crate::i18n::keep_name(game);
    match o {
        O::Sent => Some(format!("Save and Continue sent to RomM · {game}")),
        O::Same => Some(format!("Continue sent to RomM · {game}")),
        _ => None,
    }
}

/// The shelf's line after a game: what the save sync did ([`saves_line`]) and what became of the Continue that went up
/// after it (`cont_up`). A save's news never hides that the Continue waits to go up (RomM unreachable, a pairing without
/// access): both are said, the Continue's after the save's. A Continue that stays here for good (changed since, too big)
/// is said by the game card's manual sync, not after every game.
pub fn after_game_line(
    o: &crate::romm_saves::Outcome,
    cont_up: &crate::romm_states::Up,
    first: bool,
    waits: bool,
    history: bool,
    game: &str,
) -> Option<String> {
    use crate::romm_states::Up;
    if let Some(line) = continue_line(o, *cont_up == Up::Sent, first, game) {
        return Some(line);
    }
    let save = saves_line(o, game, When::AfterGame, first, waits, history);
    let Up::Waiting(f) = cont_up else { return save };
    match save {
        Some(line) if same_failure(o, Some(f)) => Some(line),
        Some(line) => Some(format!("{line} · {CONTINUE_DIDNT_SYNC}")),
        None => Some(match f {
            Failure::SignedOut => Failure::SignedOut.words(),
            Failure::NoAccess => "Can't sync saves · Pair again in Settings › Games › RomM".into(),
            _ => {
                let game = crate::i18n::keep_name(game);
                format!("Couldn't reach RomM · Continue of {game} goes up next time")
            }
        }),
    }
}

/// Calm one-line result of a manual single-game save sync from a game's card: `(message, is_error)`.
pub fn manual_sync_line(
    o: &crate::romm_saves::Outcome,
    cont_up: &crate::romm_states::Up,
    cont_down: Option<&crate::romm_states::Down>,
    history: bool,
) -> (String, bool) {
    let report = cont_down.map(|d| crate::romm_states::DownReport { down: d.clone(), foreign_states: 0 });
    manual_sync_line_for(o, crate::romm_saves::UnsyncedSaves::None, cont_up, report.as_ref(), history)
}

/// Full one-line result of a manual single-game save sync, surfacing Continue failures/skips and unsynced saves on
/// RomM honestly instead of claiming "Up to date".
pub fn manual_sync_line_for(
    o: &crate::romm_saves::Outcome,
    unsynced: crate::romm_saves::UnsyncedSaves,
    cont_up: &crate::romm_states::Up,
    cont_down: Option<&crate::romm_states::DownReport>,
    history: bool,
) -> (String, bool) {
    use crate::romm_saves::{Outcome as O, UnsyncedSaves};
    use crate::romm_states::{Down, Skip, Up};

    let sent_cont = *cont_up == Up::Sent;
    let down = cont_down.map(|r| &r.down);
    let foreign_states = cont_down.map_or(0, |r| r.foreign_states);
    let came_cont = matches!(down, Some(Down::Came));

    let cont_err: Option<(String, bool)> = match (down, cont_up) {
        (Some(Down::Waiting(Failure::NoAccess)), _) | (_, Up::Waiting(Failure::NoAccess)) => {
            Some(("Can't sync saves · Pair again in Settings › Games › RomM".into(), true))
        }
        (Some(Down::Waiting(f)), _) | (_, Up::Waiting(f)) => Some((f.words(), true)),
        (Some(Down::Failed(_)), _) => Some(("Couldn't sync Continue. Your save here stays as it is.".into(), true)),
        (_, Up::Dropped(_)) => Some(("Couldn't send Continue to RomM.".into(), true)),
        (Some(Down::Late), _) => Some(("Can't sync while a game is running.".into(), true)),
        _ => None,
    };

    let cont_skip_note: Option<&'static str> = match down {
        Some(Down::Skipped(Skip::NoneForCore { others })) if !others.is_empty() => Some("RomM has a state for another core."),
        Some(Down::Skipped(Skip::NoneForCore { .. })) if foreign_states > 0 => Some("Only pocket-ui Continue states sync here."),
        Some(Down::Skipped(Skip::OtherSave)) => Some("RomM's Continue is for another save."),
        Some(Down::Skipped(Skip::OtherMaker)) => Some("Continue here is from another core."),
        Some(Down::Skipped(Skip::InUse)) => Some("Continue here is still in use."),
        Some(Down::Skipped(Skip::TooBig)) => Some("RomM's Continue is too big to sync."),
        _ if *cont_up == Up::Held => Some("Continue waits for its save to sync."),
        _ => None,
    };

    match o {
        O::Waiting(Failure::NoAccess) => ("Can't sync saves · Pair again in Settings › Games › RomM".into(), true),
        O::Waiting(f) | O::NotFetched(f) => (f.words(), true),
        O::Failed(why) if why == crate::romm_saves::TWO_SAVES => ("Two different saves. Choose one on this card.".into(), false),
        O::Failed(_) => ("Couldn't sync saves. Your save here stays as it is.".into(), true),
        O::Late => ("Can't sync while a game is running.".into(), true),
        O::KeptAside => {
            let kept = if history {
                "Your Continue is newer. RomM's save is in Older saves."
            } else {
                "Your Continue is newer. RomM's save is in the backup folder."
            };
            match cont_err {
                Some(_) => (format!("{kept} {CONTINUE_DIDNT_SYNC}."), true),
                None => (kept.into(), false),
            }
        }
        O::Same => {
            if let Some(err) = cont_err {
                err
            } else if unsynced == UnsyncedSaves::OtherEmulatorOnRomm {
                ("RomM has a newer save from another emulator.".into(), false)
            } else if unsynced == UnsyncedSaves::OutsideDefault {
                ("RomM has saves outside the default slot.".into(), false)
            } else if sent_cont {
                ("Synced: Continue sent to RomM".into(), false)
            } else if came_cont {
                ("Synced: Continue from RomM".into(), false)
            } else if let Some(note) = cont_skip_note {
                (note.into(), false)
            } else {
                ("Up to date".into(), false)
            }
        }
        O::Sent => {
            if cont_err.is_some() {
                ("Save sent to RomM, but Continue couldn't sync.".into(), true)
            } else if sent_cont {
                ("Synced: save and Continue sent".into(), false)
            } else {
                ("Synced: save sent to RomM".into(), false)
            }
        }
        O::Fetched { .. } => {
            if cont_err.is_some() {
                ("Save from RomM, but Continue couldn't sync.".into(), true)
            } else if came_cont {
                ("Synced: save and Continue from RomM".into(), false)
            } else if matches!(down, Some(Down::Skipped(Skip::NoneForCore { others })) if !others.is_empty()) {
                ("Save from RomM. State on RomM is for another core.".into(), false)
            } else if cont_skip_note.is_some() {
                ("Save from RomM, but Continue was skipped.".into(), false)
            } else {
                ("Synced: save from RomM".into(), false)
            }
        }
        O::KeptOurs => {
            if cont_err.is_some() {
                ("Kept your save, but Continue couldn't sync.".into(), true)
            } else if history {
                ("Synced: kept yours, RomM's is in Older saves".into(), false)
            } else {
                ("Synced: kept yours, RomM's is in the backup folder".into(), false)
            }
        }
        O::KeptTheirs { .. } => {
            if cont_err.is_some() {
                ("Took RomM's save, but Continue couldn't sync.".into(), true)
            } else if history {
                ("Synced: took RomM's save, yours is in Older saves".into(), false)
            } else {
                ("Synced: took RomM's save, yours is in the backup folder".into(), false)
            }
        }
    }
}

// ---- two saves of one game ----------------------------------------------------------------------------------------

/// The game card's save row while RomM and this Pocket have different saves of the game (`romm_saves::Conflict`): its
/// name and line. A opens [`SaveChoice`].
pub const TWO_SAVES_ROW: (&str, &str) = ("Two different saves", "Choose this Pocket's save or RomM's. Nothing syncs until then.");

/// One of the two saves as the choice shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceRow {
    pub label: &'static str,
    /// When it was played, its size, and for RomM's the handheld it came from.
    pub line: String,
}

/// What a press on [`SaveChoice`] asks the App to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceAct {
    None,
    Close,
    Keep(Seen, Choice),
}

/// The choice between the two saves, over the game's card. The App reads them and carries the choice out on a thread.
#[derive(Clone, Debug)]
pub struct SaveChoice {
    pub game: String,
    /// The two saves as they were read; None while they are.
    seen: Option<Seen>,
    /// Where RomM's save came from ("From RG35XX Plus"), once RomM said.
    pub from: Option<String>,
    pub sel: usize,
    /// The choice is being carried out.
    pub busy: bool,
    /// Why the last choice didn't count.
    pub message: Option<String>,
}

impl SaveChoice {
    pub fn new(game: String) -> SaveChoice {
        SaveChoice { game, seen: None, from: None, sel: 0, busy: false, message: None }
    }

    /// The two saves to choose from, read just now.
    pub fn show(&mut self, seen: Seen, message: Option<String>) {
        if self.seen.as_ref().is_none_or(|s| s.conflict.remote != seen.conflict.remote) {
            self.from = None;
        }
        (self.seen, self.busy, self.message) = (Some(seen), false, message);
    }

    pub fn rows(&self) -> Vec<ChoiceRow> {
        let Some(s) = &self.seen else { return Vec::new() };
        let line = |time: u64, size: u64| {
            let when = if time >= crate::romm_saves::CLOCK_SET { crate::sync_conflicts::when(time) } else { "Date unknown".into() };
            // RomM may not say how big a save is.
            if size > 0 { format!("{when} · {}", crate::storage::size_localized(size)) } else { when }
        };
        let r = &s.conflict.remote;
        let mut theirs = line(r.played.unwrap_or(r.updated), r.size);
        if let Some(from) = &self.from {
            theirs = format!("{theirs} · {from}");
        }
        vec![ChoiceRow { label: "This Pocket's save", line: line(s.time, s.size) }, ChoiceRow { label: "RomM's save", line: theirs }]
    }

    pub fn hints(&self) -> &'static [(&'static str, &'static str)] {
        if self.seen.is_some() && !self.busy { &[("B", "Back"), ("A", "Keep this one")] } else { &[("B", "Back")] }
    }

    pub fn press(&mut self, b: Button, confirm: Button, cancel: Button) -> ChoiceAct {
        if b == cancel {
            return ChoiceAct::Close;
        }
        let Some(seen) = self.seen.as_ref().filter(|_| !self.busy) else { return ChoiceAct::None };
        if b == Button::Up || b == Button::Down {
            self.sel = 1 - self.sel.min(1);
        } else if b == confirm {
            let act = ChoiceAct::Keep(seen.clone(), if self.sel == 0 { Choice::Ours } else { Choice::Romms });
            (self.busy, self.message) = (true, None);
            return act;
        }
        ChoiceAct::None
    }
}

/// Where a look at the two saves, or a choice between them, leaves the player.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceEnd {
    /// There is (still) something to choose: the saves as they are now.
    pub next: Option<Seen>,
    /// What to say, and whether it went wrong.
    pub say: Option<(String, bool)>,
}

/// The two saves to choose from. When they can't be told (`open` has none), the game's `sync` finds out what is left.
pub fn choice_look(open: &dyn Fn() -> Option<Seen>, sync: &mut dyn FnMut() -> (String, bool)) -> ChoiceEnd {
    if let Some(seen) = open() {
        return ChoiceEnd { next: Some(seen), say: None };
    }
    let line = sync();
    match open() {
        Some(seen) => ChoiceEnd { next: Some(seen), say: None },
        None => ChoiceEnd { next: None, say: Some(line) },
    }
}

/// What follows a choice that ended as `done`. A save that changed since it was shown is never chosen for: the game's
/// `sync` looks at both sides again, and what it leaves open is shown anew. `history` as in [`saves_line`].
pub fn choice_end(done: &Resolved, choice: Choice, history: bool, open: &dyn Fn() -> Option<Seen>, sync: &mut dyn FnMut() -> (String, bool)) -> ChoiceEnd {
    use crate::romm_saves::Outcome as O;
    let as_sync = |o: O| manual_sync_line(&o, &crate::romm_states::Up::Nothing, None, history).0;
    let why = match done {
        Resolved::Cancelled => return ChoiceEnd { next: None, say: None },
        Resolved::Done => {
            // The Continue that waited for the choice goes now, and RomM's save where it isn't the newest there.
            let _ = sync();
            let kept = if choice == Choice::Ours { O::KeptOurs } else { O::KeptTheirs { from: None } };
            return ChoiceEnd { next: None, say: Some((as_sync(kept), false)) };
        }
        Resolved::Changed | Resolved::Unknown => {
            let line = sync();
            let why = if *done == Resolved::Changed { "One of the saves changed. Choose again." } else { "RomM didn't confirm the save. Choose again." };
            let next = open();
            let say = if next.is_some() { (why.to_string(), true) } else { line };
            return ChoiceEnd { next, say: Some(say) };
        }
        Resolved::Offline(f) => as_sync(O::Waiting(f.clone())),
        Resolved::Playing => as_sync(O::Late),
        Resolved::Hardcore => "RomM plays this game in Hardcore and takes no save from here.".into(),
        Resolved::NoDevice => "Can't sync saves · Pair again in Settings › Games › RomM".into(),
        Resolved::Failed(_) => "That didn't work. Both saves are still there.".into(),
    };
    ChoiceEnd { next: open(), say: Some((why, true)) }
}

/// "Saves synced just now", "Saves synced 5 min ago", …
pub fn synced_line(at: u64, now: u64) -> String {
    let secs = now.saturating_sub(at);
    match secs {
        0..=89 => "Saves synced just now".into(),
        90..=3599 => format!("Saves synced {} min ago", secs / 60),
        3600..=172_799 => format!("Saves synced {} h ago", secs / 3600),
        _ => format!("Saves synced {} days ago", secs / 86_400),
    }
}

/// "1 game", "12 games".
pub fn games_line(n: usize) -> String {
    if n == 1 { "1 game".into() } else { format!("{n} games") }
}

/// "12 games in 3 systems", "1 game in 1 system".
pub fn summary_line(s: &Summary) -> String {
    let systems = if s.systems == 1 { "1 system".to_string() } else { format!("{} systems", s.systems) };
    format!("{} in {systems}", games_line(s.games))
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn age_line(fetched: u64, now: u64) -> String {
    let secs = now.saturating_sub(fetched);
    match secs {
        0..=89 => "Read just now".into(),
        90..=3599 => format!("Read {} min ago", secs / 60),
        3600..=172_799 => format!("Read {} h ago", secs / 3600),
        _ => format!("Read {} days ago", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Button = Button::East;
    const B: Button = Button::South;

    fn type_text(p: &mut RommPage, text: &str) -> Action {
        if let View::Keyboard(_, kb, _) = &mut p.view {
            kb.text = text.into();
        }
        p.press(Button::Start, A, B)
    }

    fn at(p: &RommPage, row: Row) -> usize {
        p.rows().iter().position(|r| *r == row).expect("the row is there")
    }

    fn account() -> Account {
        Account { server: "http://nas:8080".into(), user: "sam".into(), device_id: None, saves: true }
    }

    fn seen(save_id: u64) -> Seen {
        use crate::romm_saves::{Conflict, Remote, Why};
        let remote = Remote { save_id, md5: format!("m{save_id}"), size: 8192, updated: 1_790_000_000, played: None, device: Some("d-2".into()), snapshot_id: None, channel_id: None, rom_file_id: None };
        Seen { conflict: Conflict { why: Why::Other, head: remote.clone(), remote, since: 1 }, md5: "ours".into(), size: 32_000, time: 1_800_000_000 }
    }

    #[test]
    fn two_saves_are_shown_with_date_size_and_handheld_and_a_keeps_the_selected_one() {
        let _lang = crate::i18n::for_this_thread(crate::i18n::Lang::En);
        let mut p = SaveChoice::new("Golden Sun".into());
        assert_eq!((p.press(A, A, B), p.rows()), (ChoiceAct::None, vec![]), "nothing to choose before both were read");
        p.show(seen(7), None);
        p.from = Some("From RG35XX Plus".into());
        let rows = p.rows();
        assert_eq!((rows[0].label, rows[1].label), ("This Pocket's save", "RomM's save"));
        assert!(rows[0].line.contains("2027") && rows[0].line.ends_with("32 KB"), "{rows:?}");
        assert!(rows[1].line.contains("2026") && rows[1].line.ends_with("From RG35XX Plus"), "{rows:?}");
        p.press(Button::Down, A, B);
        assert_eq!(p.press(A, A, B), ChoiceAct::Keep(seen(7), Choice::Romms));
        assert_eq!(p.press(A, A, B), ChoiceAct::None, "one choice at a time");
        assert_eq!(p.press(B, A, B), ChoiceAct::Close);
        // Another save of RomM's by now: the handheld of the one before isn't said of it.
        p.show(seen(8), Some("One of the saves changed. Choose again.".into()));
        assert!(!p.rows()[1].line.contains("RG35XX"));
        p.press(Button::Up, A, B);
        assert_eq!(p.press(A, A, B), ChoiceAct::Keep(seen(8), Choice::Ours));
        // A clock that was never set, and a size RomM doesn't say.
        let mut odd = seen(9);
        (odd.time, odd.conflict.remote.size) = (60, 0);
        p.show(odd, None);
        assert!(p.rows()[0].line.starts_with("Date unknown · ") && !p.rows()[1].line.contains('·'), "{:?}", p.rows());
    }

    /// A choice made for saves that changed since syncs the game first and then shows what is open now; one that
    /// couldn't be carried out says why and stays open without a sync; one that counted ends.
    #[test]
    fn a_choice_that_didnt_count_is_asked_again_with_the_saves_of_now() {
        use std::cell::RefCell;
        let run = |done: Resolved, choice: Choice, after: Option<Seen>| {
            let steps = RefCell::new(Vec::new());
            let end = choice_end(&done, choice, true, &|| { steps.borrow_mut().push("open"); after.clone() }, &mut || { steps.borrow_mut().push("sync"); ("Up to date".into(), false) });
            (end, steps.into_inner())
        };
        for done in [Resolved::Changed, Resolved::Unknown] {
            let (end, steps) = run(done.clone(), Choice::Ours, Some(seen(8)));
            assert_eq!((end.next, steps), (Some(seen(8)), vec!["sync", "open"]), "{done:?}");
            assert!(end.say.is_some_and(|(l, bad)| bad && l.ends_with("Choose again.")));
            let (end, _) = run(done, Choice::Ours, None);
            assert_eq!(end, ChoiceEnd { next: None, say: Some(("Up to date".into(), false)) }, "the sync settled it");
        }
        for done in [Resolved::Offline(Failure::Unreachable), Resolved::Hardcore, Resolved::NoDevice, Resolved::Playing, Resolved::Failed("io".into())] {
            let (end, steps) = run(done.clone(), Choice::Ours, Some(seen(7)));
            assert_eq!((end.next, steps), (Some(seen(7)), vec!["open"]), "{done:?}");
            assert!(end.say.is_some_and(|(l, bad)| bad && !l.is_empty()), "{done:?}");
        }
        let (end, steps) = run(Resolved::Done, Choice::Ours, None);
        assert_eq!((end.say, steps), (Some(("Synced: kept yours, RomM's is in Older saves".into(), false)), vec!["sync"]));
        assert_eq!(run(Resolved::Done, Choice::Romms, None).0.say.unwrap().0, "Synced: took RomM's save, yours is in Older saves");
        assert_eq!(run(Resolved::Cancelled, Choice::Ours, Some(seen(7))), (ChoiceEnd { next: None, say: None }, vec![]));
    }

    #[test]
    fn a_sync_that_found_two_saves_points_to_the_card() {
        use crate::romm_saves::{Outcome as O, TWO_SAVES};
        let two = O::Failed(TWO_SAVES.into());
        for when in [When::Start, When::AfterGame] {
            assert_eq!(saves_line(&two, "Golden Sun", when, false, false, true).unwrap(), "Golden Sun: two different saves · choose one on its card");
        }
        assert_eq!(manual_sync_line(&two, &crate::romm_states::Up::Nothing, None, true), ("Two different saves. Choose one on this card.".into(), false));
    }

    #[test]
    fn a_first_pairing_asks_for_the_address_then_shows_the_code() {
        let mut p = RommPage::new(None, None, None);
        assert_eq!(p.rows(), &[Row::Server, Row::PairQr, Row::PairCode]);
        assert_eq!(p.value(Row::Server), "Not set");
        p.sel = 1;
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert!(matches!(p.view, View::Keyboard(Typing::Server, _, Then::PairQr)), "no address yet: the keyboard first");
        assert_eq!(type_text(&mut p, "nas:8080"), Action::StartPairing { server: "http://nas:8080".into() });
        assert!(matches!(p.view, View::Pairing { code: None }));
        p.event(Event::Code(Ok(Pairing { device_code: "d".into(), user_code: "M9JXERPY".into(), url: "http://nas:8080/pair/device?user_code=M9JXERPY".into(), interval: 5, expires_in: 600 })));
        assert!(matches!(&p.view, View::Pairing { code: Some(c) } if c.user_code == "M9JXERPY"));
        p.event(Event::Paired(Ok(account())));
        assert!(matches!(p.view, View::List));
        assert_eq!(p.rows(), &[Row::Server, Row::Refresh, Row::ShowGames, Row::ArtFor, Row::ArtFirst, Row::SyncSaves, Row::SyncStates, Row::Bios, Row::Unpair]);
        assert_eq!(p.busy, Some("Reading the list of games"));
        assert_eq!(p.value(Row::SyncSaves), "On", "saves sync by default after a pairing that allows it");
        assert_eq!(saves_lines(&p, 0), ["Saves sync with RomM after you play. Switch it off above anytime."], "and the page says so once");
        p.event(Event::Listed(Ok(Summary { games: 12, systems: 3, ..Summary::default() })));
        assert_eq!((p.busy, p.value(Row::Refresh)), (None, "12 games".to_string()));
    }

    #[test]
    fn b_ends_the_pairing_and_the_page() {
        let mut p = RommPage::new(None, Some("http://nas:8080".into()), None);
        p.sel = 1;
        assert_eq!(p.press(A, A, B), Action::StartPairing { server: "http://nas:8080".into() });
        let cancel = p.cancel.clone();
        assert_eq!(p.press(B, A, B), Action::Nothing);
        assert!(cancel.load(Ordering::Relaxed), "the questions to RomM stop");
        assert!(matches!(p.view, View::List) && p.busy.is_none());
        p.event(Event::Paired(Err(Failure::Stopped)));
        assert!(p.error.is_none(), "a pairing B ended says nothing more");
        assert_eq!(p.press(B, A, B), Action::Close);
    }

    #[test]
    fn a_wrong_address_or_an_old_server_is_said() {
        let mut p = RommPage::new(None, None, None);
        p.press(A, A, B);
        assert_eq!(type_text(&mut p, "ftp://nas"), Action::Nothing);
        assert!(p.error.as_deref().is_some_and(|e| e.contains("http")));
        assert_eq!(p.server, None);
        p.sel = 0;
        p.press(A, A, B);
        assert_eq!(type_text(&mut p, "192.0.2.10:8080"), Action::SaveServer("http://192.0.2.10:8080".into()));
        assert_eq!(p.row(), Row::PairQr, "on to the next step");
        p.press(A, A, B);
        p.event(Event::Code(Err(Failure::OldServer)));
        assert_eq!(p.row(), Row::PairCode, "an older RomM: pair with a code instead");
        assert!(p.error.as_deref().unwrap().contains("Pair with a code"));
        p.press(A, A, B);
        assert!(matches!(p.view, View::Keyboard(Typing::Code, _, _)));
        assert_eq!(type_text(&mut p, "1234 5678"), Action::ExchangeCode { server: "http://192.0.2.10:8080".into(), code: "12345678".into() });
        p.event(Event::Paired(Err(Failure::BadCode)));
        assert_eq!(p.error, Some(Failure::BadCode.words()));
    }

    #[test]
    fn unpair_asks_once_more() {
        let mut p = RommPage::new(Some(account()), None, Some(Summary { games: 2, systems: 1, ..Summary::default() }));
        assert_eq!(p.value(Row::Server), "nas:8080");
        p.sel = at(&p, Row::Unpair);
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.label(Row::Unpair), "Press A again to unpair");
        p.press(Button::Up, A, B);
        p.press(Button::Down, A, B);
        assert_eq!(p.label(Row::Unpair), "Unpair", "a move forgets the question");
        p.press(A, A, B);
        assert_eq!(p.press(A, A, B), Action::Unpair);
        assert!(!p.paired());
        assert_eq!(p.rows(), &UNPAIRED);
        assert_eq!(p.value(Row::Server), "nas:8080", "the address stays for a new pairing");
    }

    #[test]
    fn a_new_address_while_paired_pairs_with_it() {
        let mut p = RommPage::new(Some(account()), None, None);
        p.press(A, A, B);
        assert_eq!(type_text(&mut p, "nas:8080"), Action::SaveServer("http://nas:8080".into()), "the same server: nothing to do");
        p.press(A, A, B);
        assert_eq!(type_text(&mut p, "https://romm.example.com"), Action::StartPairing { server: "https://romm.example.com".into() });
        assert!(p.paired(), "the old pairing holds until the new one is approved");
    }

    #[test]
    fn the_lines_read_well() {
        assert_eq!(summary_line(&Summary { games: 1, systems: 1, ..Summary::default() }), "1 game in 1 system");
        assert_eq!(summary_line(&Summary { games: 12, systems: 3, ..Summary::default() }), "12 games in 3 systems");
        assert_eq!(age_line(1000, 1030), "Read just now");
        assert_eq!(age_line(1000, 1000 + 300), "Read 5 min ago");
        assert_eq!(age_line(1000, 1000 + 3 * 3600), "Read 3 h ago");
        assert_eq!(age_line(1000, 1000 + 3 * 86_400), "Read 3 days ago");
        let p = RommPage::new(None, None, None);
        for r in [Row::Server, Row::PairQr, Row::PairCode, Row::Refresh, Row::ShowGames, Row::ArtFor, Row::ArtFirst, Row::FreeArt, Row::SyncSaves, Row::SyncStates, Row::Bios, Row::Unpair] {
            assert!(!p.describe(r).is_empty() && !p.label(r).is_empty());
        }
        assert_eq!(synced_line(1000, 1030), "Saves synced just now");
        assert_eq!(synced_line(1000, 1000 + 300), "Saves synced 5 min ago");
    }

    #[test]
    fn sync_saves_switches_and_says_what_waits() {
        let mut p = RommPage::new(Some(account()), None, None);
        p.sel = at(&p, Row::SyncSaves);
        assert_eq!(p.row(), Row::SyncSaves);
        assert_eq!(p.value(Row::SyncSaves), "On");
        assert!(saves_lines(&p, 0).is_empty(), "nothing synced yet, nothing waits: no line");
        assert_eq!(p.press(A, A, B), Action::SetSaves(false));
        assert_eq!(p.value(Row::SyncSaves), "Off");
        assert_eq!(p.press(A, A, B), Action::SetSaves(true));
        p.saves.waiting = 2;
        assert_eq!(saves_lines(&p, 0), ["2 saves will go to RomM with the next sync."]);
        p.saves = Saves { on: true, waiting: 0, synced_at: 1000 };
        assert_eq!(saves_lines(&p, 1000 + 600), ["Saves synced 10 min ago"]);
        p.saves.on = false;
        assert!(saves_lines(&p, 0).is_empty(), "off: no word about saves");
    }

    #[test]
    fn every_save_sync_says_one_short_line_or_nothing() {
        use crate::romm_saves::Outcome as O;
        let line = |o: O, when: When, first: bool, waits: bool| saves_line(&o, "Golden Sun", when, first, waits, true);
        assert_eq!(line(O::Same, When::AfterGame, false, false), None, "nothing changed: quiet");
        assert_eq!(line(O::Sent, When::AfterGame, true, false).unwrap(), "Your saves now sync with RomM · Golden Sun", "the first sync is named once");
        assert_eq!(line(O::Sent, When::AfterGame, false, false).unwrap(), "Save sent to RomM · Golden Sun");
        assert_eq!(line(O::Sent, When::Start, false, false), None, "a waiting save that went up at the start: no note over the game");
        assert_eq!(line(O::Fetched { from: Some("RG35XX Plus".into()) }, When::Start, false, false).unwrap(), "Save from RomM · Golden Sun (RG35XX Plus)");
        assert_eq!(line(O::KeptOurs, When::AfterGame, false, false).unwrap(), "Golden Sun: kept yours, RomM's is in Older saves");
        assert!(line(O::KeptTheirs { from: None }, When::AfterGame, true, false).unwrap().contains("Older saves"), "a first sync that was two saves still says where the other is");
        assert!(line(O::KeptTheirs { from: None }, When::Start, false, false).unwrap().contains("Older saves"));
        assert!(saves_line(&O::KeptTheirs { from: None }, "G", When::Start, false, false, false).unwrap().contains("backup folder"));
        // The start note goes to pocket-core as finished text: in the interface's language (Plus, 04.12.: it was English).
        let de = start_note_in(crate::i18n::Lang::De, &O::KeptTheirs { from: None }, "Save Sync Test", false, true).unwrap();
        assert_eq!(de, "Save Sync Test: Spielspeicher von RomM übernommen, deiner ist unter Ältere Spielspeicher");
        assert_eq!(line(O::Waiting(Failure::Unreachable), When::AfterGame, false, false), None, "offline with nothing waiting: quiet");
        assert!(line(O::Waiting(Failure::Unreachable), When::Start, false, false).is_some(), "before a start: always said (RomM may have a newer save)");
        assert_eq!(line(O::Waiting(Failure::Unreachable), When::AfterGame, false, true).unwrap(), "Couldn't reach RomM · Golden Sun goes up with the next sync");
        assert!(line(O::Waiting(Failure::SignedOut), When::AfterGame, false, false).unwrap().contains("Pair it again"), "never silent about a lost pairing");
        assert!(line(O::Waiting(Failure::NoAccess), When::AfterGame, false, false).unwrap().starts_with("Can't sync saves"));
        assert!(line(O::Failed("x".into()), When::AfterGame, false, false).unwrap().contains("stays as it is"));
        assert!(line(O::Late, When::Start, false, false).is_some());
        assert!(line(O::NotFetched(Failure::Broke), When::Start, false, false).unwrap().starts_with("Couldn't get RomM's newer save"), "a save that couldn't come is never silent");
        assert_eq!(line(O::KeptAside, When::Start, false, false).unwrap(), "Golden Sun: your Continue is newer, RomM's save is in Older saves");
        // The Continue (`romm_states`): one line with the save's, never a second one.
        assert_eq!(continue_line(&O::Sent, true, false, "Golden Sun").unwrap(), "Save and Continue sent to RomM · Golden Sun");
        assert_eq!(continue_line(&O::Same, true, false, "Golden Sun").unwrap(), "Continue sent to RomM · Golden Sun");
        assert_eq!(continue_line(&O::Sent, false, false, "Golden Sun"), None, "no Continue went: the save's own line");
        assert_eq!(continue_line(&O::Sent, true, true, "Golden Sun"), None, "the first sync is named as before");
        assert_eq!(continue_line(&O::KeptOurs, true, false, "Golden Sun"), None, "where the other save is matters more");
        assert_eq!(continue_note_in(crate::i18n::Lang::De, "Save Sync Test"), "Fortsetzen von RomM · Save Sync Test", "the start's note in the interface's language");
        assert_eq!(crate::i18n::tr_in(crate::i18n::Lang::De, &continue_line(&O::Sent, true, false, "Save Sync Test").unwrap()), "Spielspeicher und Fortsetzen an RomM gesendet · Save Sync Test");
    }

    /// Sync Continue states: its own row right under Sync saves, On unless switched off, A switches it alone (Sync saves
    /// stays as it is), and its line says only same-core pocket-ui Continue states sync.
    #[test]
    fn sync_continue_states_is_its_own_switch_under_sync_saves() {
        let mut p = RommPage::new(Some(account()), None, None);
        for rows in [&PAIRED[..], &PAIRED_FREE[..]] {
            let saves = rows.iter().position(|r| *r == Row::SyncSaves).unwrap();
            assert_eq!(rows[saves + 1], Row::SyncStates, "right under Sync saves");
        }
        p.sel = at(&p, Row::SyncStates);
        assert_eq!((p.label(Row::SyncStates), p.value(Row::SyncStates).as_str()), ("Sync Continue states", "On"));
        assert!(p.describe(Row::SyncStates).contains("Syncs pocket-ui Continue states for the same core only."));
        assert_eq!(p.press(A, A, B), Action::SetStates(false));
        assert_eq!(p.value(Row::SyncStates), "Off");
        assert_eq!(p.value(Row::SyncSaves), "On", "Sync saves stays on");
        assert_eq!(p.footer(), "Off: only in-game saves sync.");
        assert_eq!(p.press(A, A, B), Action::SetStates(true));
        p.saves.on = false;
        assert_eq!(p.describe(Row::SyncStates), "Works only while Sync saves is on.");
        assert_eq!(p.value(Row::SyncStates), "On", "its own choice is kept for when saves sync again");
    }

    #[test]
    fn a_pairing_that_may_only_read_pairs_again_for_saves() {
        let read_only = Account { saves: false, ..account() };
        let mut p = RommPage::new(Some(read_only), None, None);
        p.sel = at(&p, Row::SyncSaves);
        assert_eq!(p.value(Row::SyncSaves), "Pair again");
        assert!(p.describe(Row::SyncSaves).contains("QR code"));
        let mut off = RommPage::new(Some(account()), None, None);
        off.saves.on = false;
        assert_eq!(off.describe(Row::SyncSaves), "Off: your saves stay on this Pocket.");
        assert!(saves_lines(&p, 0).is_empty());
        assert_eq!(p.press(A, A, B), Action::StartPairing { server: "http://nas:8080".into() });
        p.event(Event::Paired(Ok(account())));
        assert_eq!(p.value(Row::SyncSaves), "On");
        assert!(p.just_paired);
        // A server that approved reading only: no promise of saves.
        p.event(Event::Paired(Ok(Account { saves: false, ..account() })));
        assert!(!p.just_paired && saves_lines(&p, 0).is_empty());
    }

    #[test]
    fn show_games_and_box_art_for_switch_and_show_their_counts() {
        use crate::romm_shelf::{Art, Games};
        let mut p = RommPage::new(Some(account()), None, Some(Summary { games: 12_345, systems: 9, ..Summary::default() }));
        assert_eq!((p.value(Row::ShowGames), p.value(Row::ArtFor)), ("All (12345)".to_string(), "All games".to_string()), "an existing pairing: All and All");
        p.sel = at(&p, Row::ShowGames);
        let Action::SetShelf(prefs) = p.press(A, A, B) else { panic!("Show games changes") };
        assert_eq!(prefs.games, Games::Downloaded);
        assert_eq!(p.value(Row::ShowGames), "Downloaded", "counted on a thread");
        p.event(Event::Sizes(Sizes { on_card: 87, ..Sizes::default() }));
        assert_eq!(p.value(Row::ShowGames), "Downloaded (87)");
        assert!(p.describe(Row::ShowGames).starts_with("Only games on this Pocket"));
        p.sel = at(&p, Row::ArtFor);
        let Action::SetShelf(prefs) = p.press(A, A, B) else { panic!("Box art for changes") };
        assert_eq!((prefs.art, p.value(Row::ArtFor).as_str()), (Art::Downloaded, "Downloaded games"));
        assert_eq!(p.sizes, None, "what Delete art would remove is counted again");
        let Action::SetShelf(prefs) = p.press(A, A, B) else { panic!() };
        assert_eq!(prefs.art, Art::All);
    }

    /// Box art from RomM first: only on a paired page, Off until the player switches it, and A switches it and asks for it
    /// to be kept with Show games and Box art for as they are.
    #[test]
    fn box_art_from_romm_first_is_off_until_switched_and_only_while_paired() {
        use crate::romm_shelf::{Art, Games};
        assert!(!RommPage::new(None, Some("http://nas:8080".into()), None).rows().contains(&Row::ArtFirst), "not paired: no row");
        let mut p = RommPage::new(Some(account()), None, Some(Summary { games: 40, systems: 2, ..Summary::default() }));
        p.shelf.games = Games::Downloaded;
        p.shelf.art = Art::Downloaded;
        assert_eq!((p.label(Row::ArtFirst), p.value(Row::ArtFirst).as_str()), ("Box art from RomM first", "Off"));
        assert!(p.describe(Row::ArtFirst).starts_with("Off:"));
        p.sel = at(&p, Row::ArtFirst);
        let Action::SetShelf(prefs) = p.press(A, A, B) else { panic!("Box art from RomM first changes") };
        assert!(prefs.romm_first);
        assert_eq!((prefs.games, prefs.art), (Games::Downloaded, Art::Downloaded), "the other choices stay as they are");
        assert_eq!(p.value(Row::ArtFirst), "On");
        assert!(p.describe(Row::ArtFirst).contains("RomM covers come first"));
        assert_eq!(p.row(), Row::ArtFirst, "the selection stays on the row");
        let Action::SetShelf(prefs) = p.press(A, A, B) else { panic!() };
        assert!(!prefs.romm_first && p.value(Row::ArtFirst) == "Off");
    }

    /// Delete art is there only while Box art is for downloaded games and there is something to delete; its first A asks
    /// with the size, B keeps the pictures (and stays on the page), the second A deletes.
    #[test]
    fn delete_art_asks_with_the_size_and_b_keeps_the_pictures() {
        let mut p = RommPage::new(Some(account()), None, Some(Summary { games: 5000, systems: 4, ..Summary::default() }));
        p.event(Event::Sizes(Sizes { on_card: 3, art_files: 900, art_bytes: 340_000_000, art_games: 300 }));
        assert!(!p.rows().contains(&Row::FreeArt), "Box art for all games: nothing to offer");
        p.shelf.art = crate::romm_shelf::Art::Downloaded;
        assert!(p.rows().contains(&Row::FreeArt));
        p.sel = at(&p, Row::FreeArt);
        assert_eq!(p.value(Row::FreeArt), "340 MB");
        assert_eq!(p.press(A, A, B), Action::Nothing);
        assert_eq!(p.label(Row::FreeArt), "Press A again to delete");
        let (head, what) = p.free_question().expect("the question");
        assert_eq!(head, "Delete 340 MB of pictures?");
        assert!(what.contains("300 RomM games") && what.contains("Your own covers stay"));
        assert_eq!(p.press(B, A, B), Action::Nothing, "B keeps them and stays on the page");
        assert!(p.free_question().is_none() && p.label(Row::FreeArt) == "Delete art of other games");
        p.press(A, A, B);
        assert_eq!(p.press(A, A, B), Action::FreeArt);
        p.event(Event::Freed(340_000_000));
        assert!(!p.rows().contains(&Row::FreeArt), "nothing left to delete");
        assert_eq!(p.row(), Row::ArtFor);
        assert_eq!(p.shelf_lines(), ["Deleted 340 MB of pictures."]);
        // Nothing to delete: no row.
        p.event(Event::Sizes(Sizes { on_card: 3, ..Sizes::default() }));
        assert!(!p.rows().contains(&Row::FreeArt));
        // A count that brings the row back while Sync saves is selected: the selection stays on Sync saves.
        p.sel = at(&p, Row::SyncSaves);
        p.event(Event::Sizes(Sizes { on_card: 3, art_files: 5, art_bytes: 5_000, art_games: 1 }));
        assert!(p.rows().contains(&Row::FreeArt));
        assert_eq!(p.row(), Row::SyncSaves);
        // A new count while the question is open: asked again with the new size.
        p.sel = at(&p, Row::FreeArt);
        p.press(A, A, B);
        assert!(p.footer().starts_with("Delete 5 KB of pictures?"), "{}", p.footer());
        p.event(Event::Sizes(Sizes { on_card: 3, art_files: 6, art_bytes: 9_000, art_games: 2 }));
        assert!(!p.confirm_free && p.free_question().is_none());
        assert_eq!(p.press(A, A, B), Action::Nothing, "the first A asks again");
    }

    #[test]
    fn a_big_new_pairing_says_why_box_art_is_for_downloaded_games() {
        let mut p = RommPage::new(Some(account()), None, Some(Summary { games: 12_345, systems: 9, ..Summary::default() }));
        assert!(p.shelf_lines().is_empty());
        let mut prefs = crate::romm_shelf::Prefs::default().for_new_pairing();
        prefs.decide(12_345);
        p.event(Event::Shelf(prefs));
        assert_eq!(p.value(Row::ArtFor), "Downloaded games");
        assert_eq!(p.shelf_lines(), ["Your RomM list has 12345 games, so box art comes only for the ones on this Pocket. Change it under Box art for."]);
        p.sel = at(&p, Row::ArtFor);
        p.press(A, A, B);
        assert!(p.shelf_lines().is_empty(), "the player chose: no more word about it");
    }
    #[test]
    fn download_bios_files_shows_its_progress_and_says_what_it_did() {
        let mut p = RommPage::new(Some(account()), None, Some(Summary { games: 12, systems: 3, ..Summary::default() }));
        assert!(RommPage::new(None, Some("http://nas:8080".into()), None).rows().iter().all(|r| *r != Row::Bios), "only when paired");
        p.sel = at(&p, Row::Bios);
        assert_eq!(p.label(Row::Bios), "Download BIOS files");
        assert_eq!(p.press(A, A, B), Action::FetchBios);
        assert_eq!(p.busy, Some("Downloading BIOS files"));
        assert_eq!(p.press(A, A, B), Action::Nothing, "one run at a time");
        p.event(Event::BiosWorking(2, 5));
        assert_eq!(p.value(Row::Bios), "2 / 5");
        p.event(Event::Bios(Ok(crate::romm_bios::Report { downloaded: vec!["a.bin".into(), "b.bin".into(), "dc/dc_boot.bin".into()], already: 2, ..Default::default() })));
        assert_eq!((p.busy, p.value(Row::Bios)), (None, String::new()));
        assert_eq!(p.bios.lines, ["3 BIOS files downloaded."]);
        p.press(A, A, B);
        assert!(p.bios.lines.is_empty(), "a new run starts without the old line");
        p.event(Event::Bios(Ok(crate::romm_bios::Report { already: 4, ..Default::default() })));
        assert_eq!(p.bios.lines, ["All BIOS files are already on this Pocket."]);
    }

    #[test]
    fn a_pairing_refused_the_bios_files_offers_to_pair_again() {
        let mut p = RommPage::new(Some(account()), None, None);
        p.sel = at(&p, Row::Bios);
        p.press(A, A, B);
        p.event(Event::Bios(Err(Failure::NoAccess)));
        assert_eq!(p.value(Row::Bios), "Pair again");
        assert_eq!(p.describe(Row::Bios), "Pair again by QR code to download BIOS files (RomM 5.0 and newer).");
        assert_eq!(p.bios.lines, [crate::romm_bios::REFUSED]);
        // A: the QR code pairing, which asks RomM for the BIOS files too.
        assert_eq!(p.press(A, A, B), Action::StartPairing { server: "http://nas:8080".into() });
        p.event(Event::Paired(Ok(account())));
        assert_eq!(p.value(Row::Bios), "", "a new pairing is asked anew");
        assert!(p.bios.lines.is_empty());
        // Offline: the network's words, and the row stays a download.
        p.sel = at(&p, Row::Bios);
        p.busy = None;
        p.press(A, A, B);
        p.event(Event::Bios(Err(Failure::Unreachable)));
        assert_eq!(p.bios.lines, [Failure::Unreachable.words()]);
        assert_eq!(p.value(Row::Bios), "");
    }

    #[test]
    fn manual_sync_and_start_notes_surface_continue_errors_skips_and_unsynced_saves() {
        use crate::romm_saves::{Outcome as O, UnsyncedSaves};
        use crate::romm_states::{Down, DownReport, Skip, Up};

        let rep = |down: Down, foreign_states: usize| DownReport { down, foreign_states };

        // Clean no-op still says "Up to date".
        assert_eq!(
            manual_sync_line_for(&O::Same, UnsyncedSaves::None, &Up::Nothing, Some(&rep(Down::Same, 0)), true),
            ("Up to date".into(), false),
        );

        // Every Continue failure is reported as an error, both when battery save is Same AND when battery save synced!
        for down_err in [
            Down::Waiting(Failure::Unreachable),
            Down::Waiting(Failure::NoAccess),
            Down::Waiting(Failure::SignedOut),
            Down::Failed("io error".into()),
            Down::Late,
        ] {
            let (msg_same, err_same) = manual_sync_line_for(&O::Same, UnsyncedSaves::None, &Up::Nothing, Some(&rep(down_err.clone(), 0)), true);
            assert!(err_same && msg_same != "Up to date", "Same + {down_err:?} must report error, got {msg_same:?}");
            for save_ok in [O::Sent, O::Fetched { from: None }, O::KeptOurs, O::KeptTheirs { from: None }] {
                let (msg, err) = manual_sync_line_for(&save_ok, UnsyncedSaves::None, &Up::Nothing, Some(&rep(down_err.clone(), 0)), true);
                assert!(err && msg.contains("Continue"), "{save_ok:?} + {down_err:?} must flag Continue failure, got {msg:?}");
            }
        }
        for up_err in [Up::Waiting(Failure::Unreachable), Up::Waiting(Failure::NoAccess), Up::Dropped("disk".into())] {
            let (msg, err) = manual_sync_line_for(&O::Same, UnsyncedSaves::None, &up_err, None, true);
            assert!(err && msg != "Up to date", "Same + {up_err:?} must report error, got {msg:?}");
        }

        // Every actionable Continue skip or unsynced remote save never claims "Up to date".
        for (skip, foreign, want) in [
            (Skip::NoneForCore { others: vec!["mgba".into()] }, 0, "RomM has a state for another core."),
            (Skip::NoneForCore { others: Vec::new() }, 2, "Only pocket-ui Continue states sync here."),
            (Skip::OtherSave, 0, "RomM's Continue is for another save."),
            (Skip::OtherMaker, 0, "Continue here is from another core."),
            (Skip::InUse, 0, "Continue here is still in use."),
            (Skip::TooBig, 0, "RomM's Continue is too big to sync."),
        ] {
            let (msg, err) = manual_sync_line_for(&O::Same, UnsyncedSaves::None, &Up::Nothing, Some(&rep(Down::Skipped(skip), foreign)), true);
            assert_eq!((msg.as_str(), err), (want, false));
        }
        assert_eq!(
            manual_sync_line_for(&O::Same, UnsyncedSaves::None, &Up::Held, None, true),
            ("Continue waits for its save to sync.".into(), false),
        );
        assert_eq!(
            manual_sync_line_for(&O::Same, UnsyncedSaves::OtherEmulatorOnRomm, &Up::Nothing, None, true),
            ("RomM has a newer save from another emulator.".into(), false),
        );
        assert_eq!(
            manual_sync_line_for(&O::Same, UnsyncedSaves::OutsideDefault, &Up::Nothing, None, true),
            ("RomM has saves outside the default slot.".into(), false),
        );
        assert_eq!(
            manual_sync_line_for(&O::Fetched { from: None }, UnsyncedSaves::None, &Up::Nothing, Some(&rep(Down::Skipped(Skip::NoneForCore { others: vec!["mgba".into()] }), 0)), true),
            ("Save from RomM. State on RomM is for another core.".into(), false),
        );
        assert_eq!(
            manual_sync_line_for(&O::Fetched { from: None }, UnsyncedSaves::None, &Up::Nothing, Some(&rep(Down::Skipped(Skip::OtherSave), 0)), true),
            ("Save from RomM, but Continue was skipped.".into(), false),
        );

        // Start notes surface Continue errors/timeouts instead of returning None silently.
        let en = crate::i18n::Lang::En;
        assert_eq!(
            start_note_with_continue_in(en, &O::Same, Some(&Down::Came), "Golden Sun", false, true).as_deref(),
            Some("Continue from RomM · Golden Sun"),
        );
        assert_eq!(
            start_note_with_continue_in(en, &O::Same, Some(&Down::Waiting(Failure::Unreachable)), "Golden Sun", false, true).as_deref(),
            Some("Couldn't get RomM's Continue · playing this Pocket's save"),
        );
        assert_eq!(
            start_note_with_continue_in(en, &O::Same, Some(&Down::Failed("io".into())), "Golden Sun", false, true).as_deref(),
            Some("Couldn't load RomM's Continue · playing this Pocket's save"),
        );
        assert_eq!(
            start_note_with_continue_in(en, &O::Same, Some(&Down::Late), "Golden Sun", false, true).as_deref(),
            Some("RomM took too long · playing this Pocket's save"),
        );
        assert_eq!(
            start_note_with_continue_in(en, &O::Same, Some(&Down::Waiting(Failure::NoAccess)), "Golden Sun", false, true).as_deref(),
            Some("Can't sync saves · Pair again in Settings › Games › RomM"),
        );
        assert_eq!(start_note_with_continue_in(en, &O::Same, Some(&Down::Same), "Golden Sun", false, true), None);

        // After-game shelf line surfaces Continue upload failures when battery save was unchanged.
        assert_eq!(
            after_game_line(&O::Same, &Up::Waiting(Failure::Unreachable), false, false, true, "Golden Sun").as_deref(),
            Some("Couldn't reach RomM · Continue of Golden Sun goes up next time"),
        );
        assert_eq!(
            after_game_line(&O::Same, &Up::Waiting(Failure::NoAccess), false, false, true, "Golden Sun").as_deref(),
            Some("Can't sync saves · Pair again in Settings › Games › RomM"),
        );
        assert_eq!(
            after_game_line(&O::Same, &Up::Waiting(Failure::SignedOut), false, false, true, "Golden Sun").as_deref(),
            Some(Failure::SignedOut.words().as_str()),
        );
        assert_eq!(after_game_line(&O::Same, &Up::Nothing, false, false, true, "Golden Sun"), None);
    }

    /// A save's news never hides that its Continue didn't sync: before the start (the Continue that should have come)
    /// and after the game (the Continue that should have gone up), both are said; the same reason is said once.
    /// Manual sync never hides a Continue error behind "your Continue is newer" either.
    #[test]
    fn save_news_never_hides_a_continue_failure() {
        use crate::romm_saves::Outcome as O;
        use crate::romm_states::{Down, Up};
        let en = crate::i18n::Lang::En;

        for (o, save_line) in [
            (O::Fetched { from: None }, "Save from RomM · Golden Sun"),
            (O::KeptTheirs { from: None }, "Golden Sun: took RomM's save, yours is in Older saves"),
            (O::KeptOurs, "Golden Sun: kept yours, RomM's is in Older saves"),
            (O::KeptAside, "Golden Sun: your Continue is newer, RomM's save is in Older saves"),
        ] {
            for down in [Down::Waiting(Failure::Unreachable), Down::Failed("io".into()), Down::Late] {
                assert_eq!(
                    start_note_with_continue_in(en, &o, Some(&down), "Golden Sun", false, true).as_deref(),
                    Some(format!("{save_line} · Continue couldn't sync").as_str()),
                    "{o:?} + {down:?}",
                );
            }
            assert_eq!(start_note_with_continue_in(en, &o, Some(&Down::Same), "Golden Sun", false, true).as_deref(), Some(save_line));
        }
        // The save's own line already says the reason: said once.
        assert_eq!(
            start_note_with_continue_in(en, &O::Waiting(Failure::Unreachable), Some(&Down::Waiting(Failure::Unreachable)), "Golden Sun", false, true)
                .as_deref(),
            Some("Couldn't reach RomM · playing this Pocket's save"),
        );

        // After the game.
        assert_eq!(
            after_game_line(&O::Sent, &Up::Waiting(Failure::Unreachable), false, false, true, "Golden Sun").as_deref(),
            Some("Save sent to RomM · Golden Sun · Continue couldn't sync"),
        );
        assert_eq!(
            after_game_line(&O::Fetched { from: None }, &Up::Waiting(Failure::NoAccess), false, false, true, "Golden Sun").as_deref(),
            Some("Save from RomM · Golden Sun · Continue couldn't sync"),
        );
        assert_eq!(
            after_game_line(&O::Sent, &Up::Sent, false, false, true, "Golden Sun").as_deref(),
            Some("Save and Continue sent to RomM · Golden Sun"),
        );
        assert_eq!(after_game_line(&O::Sent, &Up::Nothing, false, false, true, "Golden Sun").as_deref(), Some("Save sent to RomM · Golden Sun"));
        assert_eq!(
            after_game_line(&O::Waiting(Failure::Unreachable), &Up::Waiting(Failure::Unreachable), false, true, true, "Golden Sun").as_deref(),
            Some("Couldn't reach RomM · Golden Sun goes up with the next sync"),
        );

        // Both parts reach the player in their language.
        let de = crate::i18n::tr_in(crate::i18n::Lang::De, "Save sent to RomM · Golden Sun · Continue couldn't sync");
        assert!(!de.contains("Continue couldn't sync") && !de.contains("Save sent"), "{de}");
        assert!(de.contains("Golden Sun"), "{de}");

        // Manual sync: a newer Continue here plus a Continue error is an error.
        let (msg, err) = manual_sync_line_for(&O::KeptAside, crate::romm_saves::UnsyncedSaves::None, &Up::Waiting(Failure::Unreachable), None, true);
        assert!(err && msg.contains("Continue couldn't sync"), "{msg}");
        let (msg, err) = manual_sync_line_for(&O::KeptAside, crate::romm_saves::UnsyncedSaves::None, &Up::Nothing, None, true);
        assert_eq!((msg.as_str(), err), ("Your Continue is newer. RomM's save is in Older saves.", false));
    }
}
