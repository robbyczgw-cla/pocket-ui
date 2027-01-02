//! Part of the pocket-ui binary: the App's side of the game switcher (`pocket_ui::switcher`),
//! favourites (`pocket_ui::favorites`) and scrolling titles (`pocket_ui::marquee`). Kept out of
//! main.rs so the shelf and pause menu only carry small hooks.

use std::time::{Duration, Instant, SystemTime};

use pocket_ui::gfx::Canvas;
use pocket_ui::lastframe;
use pocket_ui::pad::Button;
use pocket_ui::recents;
use pocket_ui::switcher::{self, Action, Entry, Switcher};
use pocket_ui::text::{Face, Text};

use super::{stripe, system_label, system_short, App, Item, Page, Screen, CONFIRM};

/// Star next to a starred game's name: on black, and on the paper label.
const STAR: u32 = 0xf2c14e;
const STAR_ON_PAPER: u32 = 0xb07a12;

/// Room a star takes after a title set in `px`.
pub(crate) fn star_room(px: u32) -> i32 {
    px as i32 * 4 / 5
}

impl App {
    /// A starred game's star after a name set in `px`, ending at `x`.
    pub(crate) fn paint_name_star(c: &mut Canvas, x: i32, baseline: i32, px: u32) {
        let r = (px as i32 * 3 / 10).max(7);
        switcher::star(c, x + px as i32 / 5 + r, baseline - px as i32 * 36 / 100, r, STAR);
    }

    /// The Favorites shelf: starred games that are still in the library, by name.
    pub(crate) fn favorite_items(&self) -> Vec<Item> {
        let items = self
            .favorites
            .list
            .iter()
            .filter_map(|f| {
                let s = self.systems.iter().position(|s| pocket_ui::region_pairs::same_shelf(&s.name, &f.system))?;
                let g = self.systems[s].games.iter().position(|g| g.path == f.path)?;
                Some(Item::Game(s, g))
            })
            .collect::<Vec<_>>();
        // A game starred on two systems shows once (Settings > Curator > Merge versions).
        self.curator_merge(items)
    }

    pub(crate) fn is_favorite(&self, item: Item) -> bool {
        self.item_rom(item).is_some_and(|(_, path)| self.favorites.contains(&path))
    }

    /// Y on a game: star or unstar it.
    pub(crate) fn toggle_favorite(&mut self) {
        let (system, name, path) = match self.items.get(self.sel).copied() {
            Some(Item::Recent(i)) => {
                let r = &self.recents.list[i];
                (r.system.clone(), r.name.clone(), r.path.clone())
            }
            Some(Item::Game(s, g)) => (
                self.systems[s].name.clone(),
                self.systems[s].games[g].name.clone(),
                self.systems[s].games[g].path.clone(),
            ),
            _ => return,
        };
        self.toggle_game_favorite(&system, &name, &path);
    }

    /// Stars or unstars the game; None when the card refused it: then nothing has changed, and the player is told so.
    pub(crate) fn star_or_say(&mut self, system: &str, name: &str, path: &std::path::Path) -> Option<bool> {
        match self.favorites.toggle(system, name, path) {
            Ok(starred) => Some(starred),
            Err(e) => {
                self.favorite_not_saved(&e);
                None
            }
        }
    }

    pub(crate) fn favorite_not_saved(&mut self, e: &std::io::Error) {
        eprintln!("favorites: not saved: {e}");
        pocket_ui::ui_sound::refuse();
        self.warn(pocket_ui::storage_page::save_failed(pocket_ui::device::android_profile()));
    }

    /// Stars or unstars the game and says which on the shelf; returns whether it is a favourite now.
    pub(crate) fn toggle_game_favorite(&mut self, system: &str, name: &str, path: &std::path::Path) -> bool {
        let Some(starred) = self.star_or_say(system, name, path) else { return self.favorites.contains(path) };
        self.curator.touch();
        self.toast = Some((
            if starred { "Added to Favourites" } else { "Removed from Favourites" }.to_string(),
            Instant::now(),
        ));
        self.rebuild_after_favorites_change();
        // Unstarring the last favourite empties its shelf: back to Home.
        if self.screen == Screen::Favorites && self.items.is_empty() {
            self.screen = Screen::Home;
            self.rebuild();
            // On Continue, under the Search row (`app_search`).
            self.sel = Item::first_row(&self.items);
            self.prev_sel = self.sel;
        }
        starred
    }

    /// Heading of a game shelf.
    pub(crate) fn screen_title(&self) -> Option<String> {
        if self.big_live() {
            return self.big_title();
        }
        // Picking several games: how many are marked, in place of the shelf's name (`app_pick`).
        if let Some(n) = self.picking() {
            return Some(super::app_pick::selected_line(n));
        }
        match self.screen {
            Screen::Home => None,
            Screen::Games(s) => Some(self.systems[s].fullname.clone()),
            Screen::Favorites => Some("Favourites".to_string()),
            Screen::Crate => Some("Crate".to_string()),
            Screen::Trophies => Some(pocket_ui::i18n::tr("Trophies")),
            screen => self.curator_screen_title(screen),
        }
    }

    /// Width of a title with its star, before any clipping.
    pub(crate) fn title_width(&mut self, face: Face, px: u32, title: &str, fav: bool) -> i32 {
        let width = if pocket_ui::i18n::is_name(title) { self.text.literal(|text| text.width(face, px, title)) } else { self.text.width(face, px, title) };
        width + if fav { star_room(px) } else { 0 }
    }

    /// A row's title in `max_w` pixels: the selected row's scrolls when it is too long, the others end in
    /// an ellipsis. A starred game gets its star right after the name.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn draw_title(
        &mut self,
        c: &mut Canvas,
        face: Face,
        px: u32,
        x: i32,
        baseline: i32,
        max_w: i32,
        color: u32,
        title: &str,
        selected: bool,
        fav: bool,
    ) {
        let room = max_w - if fav { star_room(px) } else { 0 };
        let marquee = &mut self.marquee;
        let mut paint = |text: &mut Text| if selected {
            marquee.draw(text, c, face, px, x, baseline, room, color, title);
            text.width(face, px, title).min(room)
        } else {
            let fitted = text.fit(face, px, title, room);
            text.draw(c, face, px, x, baseline, color, &fitted)
        };
        let w = if pocket_ui::i18n::is_name(title) { self.text.literal(paint) } else { paint(&mut self.text) };
        if fav {
            App::paint_title_star(c, x + w, baseline, px, color);
        }
    }

    /// A starred game's star after a name of `color` set in `px`, ending at `x`: on paper's colours for a dark name.
    pub(crate) fn paint_title_star(c: &mut Canvas, x: i32, baseline: i32, px: u32, color: u32) {
        let r = (px as i32 * 3 / 10).max(7);
        let luma = (color >> 16 & 0xff) * 3 + (color >> 8 & 0xff) * 6 + (color & 0xff);
        let star = if luma < 1000 { STAR_ON_PAPER } else { STAR };
        switcher::star(c, x + px as i32 / 5 + r, baseline - px as i32 * 36 / 100, r, star);
    }

    pub(crate) fn switcher_entry(&self, system: &str, name: &str, path: &std::path::Path, meta: String) -> Entry {
        let mut cover = pocket_ui::covers::active_cover_path(&self.data_dir, system, path);
        // No box art of its own: the picture in the player's EmulationStation gamelist (`app_gamelist`).
        if !cover.exists() {
            cover = self.gamelist_cover(system, path).unwrap_or(cover);
        }
        Entry::new(
            system,
            name,
            path,
            system_short(&self.systems, system),
            meta,
            stripe(system),
            self.favorites.contains(path),
            Some(cover),
        )
        .with_core(&self.core_for_path(system, path))
        .with_moment(self.is_frozen_path(path))
        .with_frame(&lastframe::frame_path(&self.data_dir, system, path))
    }

    /// A game has ended: keeps the picture the pause menu showed when Quit was chosen as the game's last
    /// frame for the switcher, unless the emulator wrote a resume preview of its own during the session. The
    /// menu grabbed that picture with grim when it opened (time limits included), so nothing is captured
    /// here; scaling and writing happen on a thread. A session that ended any other way (crash, hotkey) has
    /// no frame, and the one of an earlier session goes, so the picture is never older than the last quit.
    pub(crate) fn keep_last_frame(&mut self, run: &super::Running, frame: Option<std::sync::Arc<pocket_ui::image::Image>>) {
        let started = SystemTime::now() - run.started.elapsed() - Duration::from_secs(2);
        let quit_from_menu = self.menu.as_ref().is_some_and(|m| m.quitting);
        // A Quit without saving (Settings > Continue where I quit off): the next start goes back to the last saving quit, and so does the picture of it
        // kept then (an emulator's own resume preview was not written either).
        if self.menu.as_ref().is_some_and(|m| m.discarding) {
            return;
        }
        // `frame`: the menu's picture, given by `game_exited` (Cozy's way back shows it too, `begin_eject`).
        let screen = if quit_from_menu && lastframe::needs_frame(pocket_ui::switcher::resume_preview_written_for_core(&run.system, &run.path, &run.core), started) {
            frame
        } else {
            None
        };
        let (dir, system, rom) = (self.data_dir.clone(), run.system.clone(), run.path.clone());
        match screen {
            Some(screen) => {
                let proxy = self.proxy.clone();
                std::thread::spawn(move || {
                    if !lastframe::keep(&dir, &system, &rom, &screen) {
                        lastframe::forget(&dir, &system, &rom);
                    }
                    // The TV may have read the game's picture before this was there.
                    let _ = proxy.send_event(crate::UserEvent::KeptFrameWritten);
                });
            }
            None => lastframe::forget(&dir, &system, &rom),
        }
    }

    /// Opens the switcher: on the shelf with the recent games, in a game with the running one first.
    pub(crate) fn open_switcher(&mut self, in_game: bool, from_menu: bool) {
        let mut entries = Vec::new();
        let current = self
            .running
            .as_ref()
            .filter(|_| in_game)
            .map(|r| (r.system.clone(), r.name.clone(), r.path.clone()));
        if let Some(e) = current.as_ref().and_then(|_| self.now_playing_entry()) {
            entries.push(e);
        }
        for r in self
            .recents
            .list
            .iter()
            // A hidden system's games stay out (Settings > Games > Systems on the shelf), and games hidden on their card;
            // the one being played stays in.
            .filter(|r| current.as_ref().is_none_or(|c| c.2 != r.path) && self.recent_visible(r))
        {
            let meta = format!(
                "{}, played {}, {} in total",
                system_label(&self.systems, &r.system),
                recents::ago(r.last_played),
                recents::duration(r.play_secs)
            );
            entries.push(self.switcher_entry(&r.system, &r.name, &r.path, meta));
        }
        let only_hidden = entries.is_empty() && self.recents.list.iter().any(|r| r.path.exists() && !pocket_ui::shelf::recent_shown(&r.system, &self.hidden));
        let mut sw = Switcher::new(entries, in_game);
        sw.from_menu = from_menu;
        sw.only_hidden = only_hidden;
        self.switcher = Some(sw);
        self.held = None;
        self.marquee.restart();
    }

    /// The running game's card: the screen as the pause menu has it, the game's part of it.
    fn now_playing_entry(&self) -> Option<Entry> {
        let r = self.running.as_ref()?;
        let meta = format!("{}, playing now", system_label(&self.systems, &r.system));
        let screen = self.menu.as_ref().and_then(|m| m.frame.as_ref());
        // pocket-core draws the game where its Picture setting says; other emulators: trim the black.
        let scaling = self
            .menu
            .as_ref()
            .filter(|m| m.hosted)
            .and_then(|m| m.settings.as_ref())
            .map(|s| pocket_ui::video::VideoSettings::from_values(&s.effective()).placing(&r.system));
        let game = self.menu.as_ref().filter(|m| m.hosted).and_then(|m| m.game_rect);
        Some(self.switcher_entry(&r.system, &r.name, &r.path, meta).now_playing(screen, scaling, game))
    }

    /// pocket-core's picture of the paused game came after the switcher opened (HOME + SELECT, `app_menu_open`):
    /// the "Now playing" card shows it too.
    pub(crate) fn switcher_now_playing_picture(&mut self) {
        let Some(at) = self.switcher.as_ref().filter(|s| s.in_game).and_then(|s| s.entries.iter().position(|e| e.current)) else { return };
        if let Some(e) = self.now_playing_entry() {
            if let Some(sw) = self.switcher.as_mut() {
                sw.entries[at] = e;
            }
        }
    }

    pub(crate) fn switcher_input(&mut self, b: Button) {
        let Some(sw) = self.switcher.as_mut() else { return };
        let before = sw.sel;
        let action = sw.input(b);
        if sw.sel != before {
            self.marquee.restart();
        }
        match action {
            Action::None => {}
            Action::Close => {
                let back_to_game = sw.in_game && !sw.from_menu;
                self.switcher = None;
                if back_to_game {
                    self.resume_game(None);
                }
            }
            Action::Play(i) => {
                let e = &sw.entries[i];
                let target = (e.system.clone(), e.name.clone(), e.path.clone());
                if !sw.in_game {
                    self.launch_from_overlay(target.0, target.1, target.2);
                } else if e.current {
                    self.switcher = None;
                    self.resume_game(None);
                } else {
                    // The running game saves and quits the way Quit in the pause menu does; the chosen one
                    // starts when it has exited (`after_game_for_switcher`) and resumes from its own state.
                    pocket_ui::fast_switch::mark("switcher: A");
                    sw.switching = true;
                    self.switch_to = Some(target);
                    self.quit_for_switch();
                    pocket_ui::fast_switch::mark("switcher: quit sent");
                }
            }
            Action::Favorite(i) => {
                let e = &sw.entries[i];
                let (system, name, path) = (e.system.clone(), e.name.clone(), e.path.clone());
                let Some(starred) = self.star_or_say(&system, &name, &path) else { return };
                if let Some(e) = self.switcher.as_mut().and_then(|s| s.entries.get_mut(i)) {
                    e.favorite = starred;
                }
                if self.running.is_none() {
                    self.rebuild_after_favorites_change();
                }
            }
        }
    }

    /// Quit from the pause menu, which saves the game first (pocket-core and RetroArch write their
    /// resume state, ARMSX2 and Dolphin theirs).
    fn quit_for_switch(&mut self) {
        // Between two pocket-core games the next one starts as soon as this one has saved (`app_fast_switch`).
        if let Some(target) = self.switch_to.clone() {
            if self.quit_for_handoff(&target) {
                return;
            }
        }
        let Some(menu) = self.menu.as_mut() else { return };
        menu.page = Page::Main;
        // Always the saving Quit, whatever Settings > Continue where I quit says: switching sets a game aside, and the
        // switcher shows and continues it from where it was left.
        match menu.items().iter().position(|i| *i == super::MainItem::Quit) {
            Some(q) => menu.sel = q,
            None => return,
        }
        menu.without_saving = false;
        self.menu_input(CONFIRM);
    }

    /// In a game: HOME + SELECT opens the switcher (over the pause menu, which pauses the game), and
    /// SELECT does in the pause menu. HOME counts only on the controller SELECT was pressed on (`source`, any of its
    /// devices). Returns true when the event was the switcher's.
    pub(crate) fn switcher_in_game_input(&mut self, button: Button, pressed: bool, source: usize) -> bool {
        if self.switcher.is_some() {
            if pressed {
                self.switcher_input(button);
            }
            return true;
        }
        if !pressed || button != Button::Select {
            return false;
        }
        // Easy has no game switcher, on purpose: HOME + SELECT and SELECT in the pause menu do nothing (and no hint
        // names them). A HOME held for SELECT is no tap that opens the pause menu either.
        if self.big_on() {
            self.home_tap = false;
            return true;
        }
        if self.menu.is_none() && self.pad.same_controller_holds(source, Button::Mode) {
            // Not a HOME tap: the release must not open the pause menu on its own.
            self.home_tap = false;
            self.open_menu();
            if self.menu.is_some() {
                self.open_switcher(true, false);
            }
            return true;
        }
        if self.menu.as_ref().is_some_and(|m| m.page == Page::Main && !m.quitting) {
            self.open_switcher(true, true);
            return true;
        }
        false
    }

    /// After a game ended: start the game chosen in the switcher, if any.
    pub(crate) fn after_game_for_switcher(&mut self, retried: bool) {
        self.switcher = None;
        if let Some((system, name, path)) = self.switch_to.take() {
            // The existing error file carries text. Keep only save failures on the shelf; other notices retain
            // their established switch behavior until the status protocol can carry an explicit outcome.
            let save_failed = self.notice.as_ref().is_some_and(|n| n.text() == pocket_ui::save_trouble::MOMENT_FAILED
                || [pocket_ui::save_trouble::Trouble::Full, pocket_ui::save_trouble::Trouble::Unwritable, pocket_ui::save_trouble::Trouble::Unreadable, pocket_ui::save_trouble::Trouble::Conflict].iter().any(|t| n.text() == t.after_quit()));
            if !retried && !save_failed {
                pocket_ui::fast_switch::mark("switcher: old game done, starting the next");
                println!("switcher: starting {}", path.display());
                self.launch(system, name, path);
            }
        }
    }

    pub(crate) fn paint_switcher(&mut self, c: &mut Canvas) {
        let Some(mut sw) = self.switcher.take() else { return };
        sw.paint(c, &mut self.text, &mut self.marquee);
        let (hints, switching) = (sw.hints(), sw.switching);
        // Cards farthest first, the selected one on top: later areas win, as the cards do.
        for (x, y, w, h, i) in &sw.card_areas {
            self.hits.row(pocket_ui::touch::Area::new(*x, *y, *w, *h), *i);
            // The selected card stands in the middle, largest: that is its focus (the navigation explorer, `nav_probe`).
            if *i == sw.sel {
                pocket_ui::nav_probe::focus(c, (*x, *y, *w, *h));
            }
        }
        self.hits.list(sw.sel, sw.entries.len(), switcher::step(c.w) / 2.0, 0.0);
        self.switcher = Some(sw);
        self.status_pill(c);
        if !switching {
            self.nu_hints(c, &hints);
        }
    }
}
