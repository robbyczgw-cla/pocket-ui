//! Part of the pocket-ui binary: the pause menu's Players page (`pocket_ui::players_page`), and what pocket-ui does
//! when controllers come and go (`players_event`).
//!
//! The page shows pocket-core's seats (`players::SEATS_FILE`): read when it opens, and again whenever a thread of its
//! own sees the file change (it looks every 250 ms while the page is open; closed, nothing is read). A on a controller
//! makes it the selected player: the new order goes to `players.json` and pocket-core hears `players` on its FIFO, off
//! the UI thread; pocket-core seats everyone and writes the file again, which the page then shows.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use pocket_ui::control;
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::{Button, PadEvent, BUILTIN};
use pocket_ui::players::{self, Named, Order, Seats, SeatsView, MAX};
use pocket_ui::players_page::{Action, PlayersPage};
use pocket_ui::text::Face;

use winit::application::ApplicationHandler;
use winit::event_loop::ActiveEventLoop;

use super::{stripe, App, MainItem, Page, UserEvent, CANCEL, CONFIRM, DUST, NU_BTN_PAD, NU_PAD, NU_SMALL};
use pocket_ui::palette::pal;

/// How often the reader looks at pocket-core's seats while the page is open.
const LOOK_EVERY: Duration = Duration::from_millis(250);

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Tells the UI thread when pocket-core wrote new seats, until the page closes.
fn start_reader(page: &PlayersPage, proxy: winit::event_loop::EventLoopProxy<UserEvent>) {
    let alive = page.alive.clone();
    let spawned = std::thread::Builder::new().name("players".into()).spawn(move || {
        let path = Path::new(players::SEATS_FILE);
        let mut seen = modified(path);
        while alive.load(Ordering::Relaxed) {
            std::thread::sleep(LOOK_EVERY);
            let now = modified(path);
            if now != seen {
                seen = now;
                if proxy.send_event(UserEvent::Players).is_err() {
                    return;
                }
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("players: can't start the reader: {e}");
    }
}

/// Made-up controllers for `--snapshot players:<case>`.
fn demo(case: &str) -> Option<(SeatsView, usize)> {
    let n = |key: &str, name: &str| Some(Named { key: key.into(), name: name.into() });
    let pocket = || n(BUILTIN, "Pocket");
    Some(match case {
        "two" => (SeatsView { seats: vec![pocket(), n("bt:a", "DualSense"), None, None], spare: vec![] }, 1),
        "promoted" => (SeatsView { seats: vec![n("bt:a", "DualSense"), pocket(), None, None], spare: vec![] }, 0),
        "gap" => (SeatsView { seats: vec![pocket(), None, n("bt:b", "Xbox"), None], spare: vec![] }, 1),
        "four" => (SeatsView { seats: vec![pocket(), n("bt:a", "DualSense"), n("bt:b", "Xbox"), n("bt:c", "Pro Controller")], spare: vec![] }, 3),
        "five" => (
            SeatsView { seats: vec![pocket(), n("bt:a", "DualSense"), n("bt:b", "Xbox"), n("bt:c", "Pro Controller")], spare: vec![Named { key: "bt:d".into(), name: "8BitDo Ultimate 2C".into() }] },
            2,
        ),
        _ => return None,
    })
}

impl App {
    /// Several controllers: a pad event of one device becomes what changed for all of them together
    /// (`PadState::merge`): nothing (another controller holds that button already, or still), the event, or for a
    /// device that went away the releases it causes. All but the last go through `user_event` right here, the last
    /// is returned for it. Controllers coming and going also update the Players item and page.
    pub(crate) fn merge_pad(&mut self, el: &ActiveEventLoop, ev: UserEvent) -> Option<UserEvent> {
        let pe = match ev {
            UserEvent::Merged(pe) => return Some(UserEvent::Pad(pe)),
            UserEvent::Pad(pe) => pe,
            ev => return Some(ev),
        };
        let captured = self.controller_capture(&pe);
        // Test buttons sees each controller's own events, before they are merged.
        self.test_buttons_event(&pe);
        let roster = matches!(pe, PadEvent::Connected { .. } | PadEvent::Disconnected { .. });
        let gone = matches!(pe, PadEvent::Disconnected { .. });
        if gone {
            // A pulled controller cancels any pending X hold before `Mux` emits its synthetic release (`box_key`), and its own
            // Y's on the Lens (`curator_page::ClearKey`).
            self.box_key.cancel_on_pad(&pe);
            self.curator.clear_key.cancel_on_pad(&pe);
        }
        // The Lens hears its Y let go by the controller that pressed it, also while another one holds Y (`ClearKey::merge`).
        let mut merged = self.curator.clear_key.merge(&mut self.pad, pe);
        // The power key's release that `Mux` makes up for a device that went away is no release: sleep forgets the press
        // (it confirmed a held power menu entry). Other buttons' releases stay.
        if gone {
            let before = merged.len();
            merged.retain(|e| !matches!(e, PadEvent::Button { button: pocket_ui::pad::Button::Power, pressed: false, .. }));
            if merged.len() != before {
                self.sleep.power_key_lost();
            }
        }
        if roster {
            Order::remember_async(self.data_dir.clone(), self.pad.controllers());
            self.dock_sync_players();
            self.players_event();
            self.test_buttons_roster();
        }
        if captured { return None; }
        let last = merged.pop()?;
        for m in merged {
            self.user_event(el, UserEvent::Merged(m));
        }
        Some(UserEvent::Pad(last))
    }

    /// The pause menu lists Players: a pocket-core game, and two or more controllers that can play.
    pub(crate) fn players_item(&self) -> bool {
        self.running.as_ref().is_some_and(|r| r.hosted()) && self.pad.controllers().iter().filter(|c| players::seatable(c)).count() >= 2
    }

    /// What the page shows before pocket-core has written its seats: everyone seated as pocket-core would at a start.
    fn seats_guess(&self) -> SeatsView {
        let connected = self.pad.controllers();
        let seats = Seats::arrange(&Order::load(&self.data_dir).order, &connected, players::Mode::Compact);
        SeatsView::of(&seats, &connected)
    }

    /// A on "Players" in the pause menu.
    pub(crate) fn open_players(&mut self) {
        let view = SeatsView::read(Path::new(players::SEATS_FILE)).unwrap_or_else(|| self.seats_guess());
        let page = PlayersPage::new(view);
        start_reader(&page, self.proxy.clone());
        if let Some(menu) = self.menu.as_mut() {
            menu.players = Some(page);
            menu.page = Page::Players;
        }
    }

    /// A button on the page, from controller `source`.
    pub(crate) fn players_input(&mut self, b: Button, source: usize) {
        let from = self.pad.controller_of(source);
        let Some(menu) = self.menu.as_mut() else { return };
        let Some(page) = menu.players.as_mut() else {
            menu.page = Page::Main;
            return;
        };
        let row = page.sel;
        match page.press(b, &from, CONFIRM, CANCEL) {
            Action::Nothing => {}
            Action::Close => {
                menu.players = None;
                menu.page = Page::Main;
                menu.sel = menu.items().iter().position(|i| *i == MainItem::Players).unwrap_or(0);
            }
            Action::Assign => {
                println!("players: {} is player {}", from.key, row + 1);
                let seats = page.seats.clone();
                let data_dir = self.data_dir.clone();
                let docked = self.dock_active();
                if docked {
                    // Explicit manual seat choice on the Players page wins for this dock session until undock.
                    self.dock.set_manual_players_override(true);
                }
                // Serialized card write and FIFO notification off the UI thread; pocket-core reads after write.
                let notify: Option<Box<dyn FnOnce() + Send>> = Some(Box::new(|| {
                    control::pocket_core(players::COMMAND);
                }));
                if docked {
                    players::EffectiveOrderWriter::global().submit_manual_docked(
                        data_dir,
                        move |base| pocket_ui::players_page::order_of(&seats, base),
                        notify,
                    );
                } else {
                    players::EffectiveOrderWriter::global().submit_manual_handheld(
                        data_dir,
                        move |base| pocket_ui::players_page::order_of(&seats, base),
                        notify,
                    );
                }
            }
        }
    }

    /// Controllers came or went (`user_event`), or pocket-core wrote new seats (`UserEvent::Players`): the menu's
    /// Players item and the open page follow.
    pub(crate) fn players_event(&mut self) {
        let item = self.players_item();
        let Some(menu) = self.menu.as_mut() else { return };
        let mut changed = false;
        if menu.players_item != item {
            // The selected row stays on the same item when Players comes or goes above it.
            let current = menu.item();
            menu.players_item = item;
            menu.sel = menu.items().iter().position(|i| *i == current).unwrap_or(0);
            changed = true;
        }
        if let Some(page) = menu.players.as_mut() {
            if let Some(view) = SeatsView::read(Path::new(players::SEATS_FILE)) {
                changed |= page.receive(view);
            }
        }
        if changed {
            self.request_redraw();
        }
    }

    /// `--snapshot players-menu[:full]` (the main page, Players selected) or `players:<two|promoted|gap|four|five>[:<row>]`.
    pub(crate) fn players_snapshot(&mut self, state: &str) {
        let mut it = state.split(':');
        let name = it.next().unwrap_or_default();
        let (case, row) = (it.next().unwrap_or("two"), it.next().and_then(|r| r.parse::<usize>().ok()));
        let Some(menu) = self.menu.as_mut() else { return };
        menu.players_item = true;
        menu.saved = None;
        if name == "players-menu" {
            // "players-menu:full": with Achievements and Pixel Path too, the longest main page there is.
            if case == "full" {
                menu.pixel_item = true;
                menu.achievements = Some(super::app_achievements::demo_snapshot());
            }
            menu.sel = menu.items().iter().position(|i| *i == MainItem::Players).unwrap_or(0);
            return;
        }
        let Some((view, sel)) = demo(case) else {
            eprintln!("players: no such case {case}");
            return;
        };
        let mut page = PlayersPage::new(view);
        page.alive.store(false, Ordering::Relaxed);
        page.sel = row.unwrap_or(sel).min(MAX - 1);
        menu.players = Some(page);
        menu.page = Page::Players;
    }

    /// Player 1 to 4 as the Options pages' rows (the selected one on paper with the system's colour at its start), then
    /// what A does for the selected player, and who waits for a seat.
    pub(crate) fn paint_players(&mut self, c: &mut Canvas) {
        let Some(page) = self.menu.as_ref().and_then(|m| m.players.as_ref()) else { return };
        let (seats, spare, sel) = (page.seats.clone(), page.spare.clone(), page.sel.min(MAX - 1));
        let accent = self.running.as_ref().map_or(DUST, |r| stripe(&r.system));
        let pad = NU_PAD;
        self.status_pill(c);
        self.text.draw(c, Face::Title, 50, pad + NU_BTN_PAD, pocket_ui::kit::header_title(c.h), pal().chalk, "Players");

        let (row, font) = (pocket_ui::type_scale::row(66, 36), 36u32);
        let top = pocket_ui::kit::header_bottom(c.h) + 12;
        let right = c.w - pad;
        for (i, seat) in seats.iter().enumerate().take(MAX) {
            let y = top + i as i32 * row;
            let base = y + row / 2 + pocket_ui::type_scale::mid(font);
            let name = format!("Player {}", i + 1);
            let name_w = self.text.width(Face::Body, font, &name) + 2 * NU_BTN_PAD;
            if i == sel {
                pocket_ui::kit::selection_striped(c, pad, y, right - pad, row, accent);
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, pal().ink, &name);
            } else {
                self.text.draw(c, Face::Body, font, pad + NU_BTN_PAD, base, 0xffffff, &name);
            }
            let (value, colour) = match seat {
                Some(n) => (n.name.clone(), if i == sel { pal().ink } else { 0xffffff }),
                None => ("No controller".to_string(), if i == sel { pal().label_dust } else { 0x9a978f }),
            };
            let value = self.text.fit(Face::Body, font, &value, right - NU_BTN_PAD - (pad + name_w + 40));
            self.text.draw_right(c, Face::Body, font, right - NU_BTN_PAD, base, colour, &value);
        }

        let x = pad + NU_BTN_PAD;
        let room = (right - NU_BTN_PAD - x).max(1);
        let ask = format!("Press A on the controller for Player {}.", sel + 1);
        let more = "One press per controller, then the next player is selected.";
        let ask_lines = self.text.wrap_prose(Face::Body, NU_SMALL, &ask, room);
        let mut more_lines = self.text.wrap_prose(Face::Body, 26, more, room);
        let ask_step = pocket_ui::type_scale::line(NU_SMALL, 10);
        let more_step = pocket_ui::type_scale::line(26, 10);
        let rows_bottom = top + MAX as i32 * row;
        let hints_limit = pocket_ui::kit::hint_bar_top(c.h) - 12 - pocket_ui::type_scale::px(26) as i32 / 3;
        let (mut lead, mut gap_more, mut gap_spare) = (58, 6, 22);
        let spare_h = if spare.is_empty() { 0 } else { more_step + gap_spare };
        let needed = |lead: i32, gap_more: i32, more_n: usize, spare_h: i32| {
            lead + (ask_lines.len().saturating_sub(1) as i32) * ask_step + ask_step + gap_more + (more_n.saturating_sub(1) as i32) * more_step + spare_h
        };
        if rows_bottom + needed(lead, gap_more, more_lines.len(), spare_h) > hints_limit {
            lead = (pocket_ui::type_scale::px(NU_SMALL) as i32 + 12).min(lead);
            gap_more = 2;
            gap_spare = 10;
            let tight_spare = if spare.is_empty() { 0 } else { more_step + gap_spare };
            while more_lines.len() > 1 && rows_bottom + needed(lead, gap_more, more_lines.len(), tight_spare) > hints_limit {
                more_lines = self.text.wrap_prose_at_most(Face::Body, 26, more, room, more_lines.len() - 1);
            }
        }
        let mut y = rows_bottom + lead;
        for (i, line) in ask_lines.iter().enumerate() {
            if i > 0 {
                y += ask_step;
            }
            self.text.draw(c, Face::Body, NU_SMALL, x, y, 0xffffff, line);
        }
        y += ask_step + gap_more;
        for (i, line) in more_lines.iter().enumerate() {
            if i > 0 {
                y += more_step;
            }
            self.text.draw(c, Face::Body, 26, x, y, 0xaaa79f, line);
        }
        if !spare.is_empty() {
            y += more_step + gap_spare;
            let names: Vec<&str> = spare.iter().map(|n| n.name.as_str()).collect();
            let waiting = self.text.fit(Face::Body, 26, &format!("Waiting for a free player: {}", names.join(", ")), room);
            self.text.draw(c, Face::Body, 26, x, y, 0xaaa79f, &waiting);
        }
        self.nu_hints(c, &[("B", "Back"), ("A", "Choose")]);
    }
}

