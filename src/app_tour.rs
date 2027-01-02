//! Part of the pocket-ui binary: the feature cards outside the first start (`pocket_ui::features`). Settings → Tour
//! runs six basics and the reading choice; after an update, "New in this version" shows the features newer than the version last
//! seen, once, over the shelf. The cards change a copy of the App's switches (`features::Switches`), which
//! `adopt_switches` puts back and saves the way each Settings page does; the first start's cards (`setup.rs`) come
//! back through the same function. Nothing runs at a normal start: one comparison of two version strings, after
//! the first frame.

use pocket_ui::curator::prefs::Prefs;
use pocket_ui::features::{self, Cards, Mode, Out, Switches};
use pocket_ui::gfx::Canvas;
use pocket_ui::leds::{self, Job};
use pocket_ui::over_game::Level;
use pocket_ui::pad::Button;
use pocket_ui::update;
use pocket_ui::update_tour::UpdateTour;

use super::{App, SettingsPage};

/// Settings → Tour and "New in this version".
#[derive(Default)]
pub(crate) struct TourUi {
    /// The cards on screen (Settings → Tour).
    pub cards: Option<Cards>,
    /// The update tour on screen (`pocket_ui::update_tour`): what is new since the version last seen.
    pub update: Option<UpdateTour>,
    /// The update tour opened in this run: other once-only notes wait for the next start (Your year's).
    pub shown_this_run: bool,
    /// Cards put off with Later (settings.json `tour_later`).
    pub later: Vec<String>,
    /// The version whose new cards were shown (settings.json `seen_version`).
    pub seen_version: Option<String>,
    /// "New in this version" was looked at in this run.
    checked: bool,
}

impl TourUi {
    /// What settings.json had: the cards put off and the version last seen.
    pub fn new(later: Vec<String>, seen_version: Option<String>) -> TourUi {
        TourUi {
            later,
            seen_version,
            ..Default::default()
        }
    }

    pub fn is_open(&self) -> bool {
        self.cards.is_some() || self.update.is_some()
    }
}

impl App {
    /// The App's switches as the cards see them.
    pub(crate) fn switches(&self) -> Switches {
        Switches {
            motion: pocket_ui::motion::level(),
            text_size: pocket_ui::type_scale::get(),
            font: pocket_ui::font_style::get(),
            on_start: self.on_start,
            remember_quit: self.remember_quit,
            frames: self.frames,
            over_game: self.over_game,
            curator: self.curator.prefs.clone(),
            sound: self.sound,
            haptics: pocket_ui::rumble::menu_haptics(),
            leds: self.leds,
            screenscraper: self.screenscraper.row.on,
            screenscraper_show: self.screenscraper.row.show,
            shelf_order: self.series.order,
            trophies: pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::Trophies),
            seasons: self.seasons.index(),
            tv_played: pocket_ui::look_settings::tv_played(),
            lower_screen: self.second_screen_mode(),
            companion: self.companion,
            colours: pocket_ui::palette::colours(),
            colours_before: pocket_ui::palette::colours(),
            desk_charge: pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::DeskCharge),
            lower_play: self.lower_play,
            headphone_pause: self.headphone_pause,
            theme: self.theme,
            pocket_tv: self.pocket_tv.config().mode,
        }
    }

    /// Takes switches back from the cards or the first start's profiles: each one that changed is used at once and
    /// saved in its own file, as its Settings page does it.
    pub(crate) fn adopt_switches(&mut self, s: &Switches) {
        let mut settings = false;
        // Trophies is a Cozy extra: switched and saved as its row on the page does it (`switch_extra`).
        if s.trophies != pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::Trophies) {
            self.switch_extra(pocket_ui::cozy_extras::Extra::Trophies);
        }
        if s.motion != pocket_ui::motion::level() {
            pocket_ui::motion::set_level(s.motion);
            settings = true;
        }
        if s.text_size != pocket_ui::type_scale::get() {
            // Kept by `set_text_size` itself (and the glyphs of the new size drawn ahead).
            self.set_text_size(s.text_size);
        }
        if s.font != pocket_ui::font_style::get() {
            // As Settings › Look › Style does it (`step_font`): used from the next frame on, kept in settings.json.
            pocket_ui::font_style::set(s.font);
            self.cases_look_changed();
            settings = true;
        }
        if s.on_start != self.on_start {
            self.on_start = s.on_start;
            settings = true;
        }
        if s.remember_quit != self.remember_quit {
            self.remember_quit = s.remember_quit;
            settings = true;
        }
        if s.frames != self.frames {
            self.frames = s.frames;
            settings = true;
        }
        // The cards know the switches from when they opened, and none of them has a shelf: the shelves are the Pocket's as
        // they are now, also after a browser or another Pocket changed them meanwhile.
        let mut curator = Prefs { shelves: self.curator.prefs.shelves.clone(), ..s.curator.clone() };
        curator.curator_stays();
        let mut refused = false;
        if curator != self.curator.prefs {
            match self.curator.prefs.edit(&self.data_dir, |p| *p = curator) {
                Ok(()) => {
                    // The pause menu reads the flag, not the file (`app_pixel_path.rs`).
                    self.pixel_path = self.curator.prefs.pixel_path;
                    self.curator_counts();
                    self.rebuild();
                }
                Err(e) => {
                    eprintln!("curator: not saved: {e}");
                    pocket_ui::ui_sound::refuse();
                    refused = true;
                }
            }
        }
        // The Pixel Path level only where the switches keep the pause menu's Pixel Path (`over_game::Level::offered`); when the
        // card refused those, a Pixel Path level asked for with them changes nothing either.
        let over_game = match s.over_game {
            Level::PixelPath if refused => self.over_game,
            level => level.offered(self.curator.prefs.pixel_path),
        };
        if over_game != self.over_game {
            self.over_game = over_game;
            settings = true;
        }
        if refused {
            // The cards still open show what is saved, and their next change doesn't bring the refused one along.
            let (curator, over_game) = (self.curator.prefs.clone(), self.over_game);
            let back = |open: &mut Switches| (open.curator, open.over_game) = (curator.clone(), over_game);
            if let Some(cards) = self.tour.cards.as_mut() {
                cards.correct(back);
            }
            if let Some(tour) = self.tour.update.as_mut() {
                back(&mut tour.switches);
            }
            if let Some(setup) = self.setup.as_mut() {
                setup.correct_switches(back);
            }
        }
        if s.sound != self.sound {
            self.sound = s.sound;
            self.sound.save(&self.data_dir);
        }
        if s.haptics != pocket_ui::rumble::menu_haptics() {
            pocket_ui::rumble::set_menu_haptics(&self.data_dir, s.haptics);
        }
        if s.leds != self.leds {
            self.leds = s.leds;
            self.leds.save(&self.data_dir);
            leds::apply_in_background(Job::Choice(self.leds));
        }
        // As Box art & downloads › ScreenScraper does it: kept; On starts the run on its rules (after the box art, online,
        // Pictures on), Off stops it (`app_screenscraper`).
        // Which pictures first (Real spines, labels, box backs, manuals, as the rows under it): a run that the On below
        // starts fetches only those.
        if s.screenscraper_show != self.screenscraper.row.show {
            self.screenscraper_pictures_switched(s.screenscraper_show);
        }
        if s.screenscraper != self.screenscraper.row.on {
            self.screenscraper_switched(s.screenscraper);
        }
        // As Settings › Look › Layout › Order does it (`take_order` in main.rs): at once, kept.
        if s.shelf_order != self.series.order {
            self.series.order = s.shelf_order;
            self.look_previews = None;
            settings = true;
            self.rebuild();
        }
        // As Settings › Look › Seasons does it (`set_seasons`): at once, kept, the room made again.
        let seasons = pocket_ui::seasons::Mode::from_index(s.seasons);
        if seasons != self.seasons {
            self.set_seasons(seasons);
        }
        // As Settings › Look › Cozy extras › Played games on TV does it (`app_cozy_extras`): at once, kept.
        if s.tv_played != pocket_ui::look_settings::tv_played() {
            pocket_ui::look_settings::set_tv_played(s.tv_played);
            self.cabinet.tv.pictures_changed();
            if s.tv_played == pocket_ui::look_settings::TvPlayed::Saved {
                self.cabinet.tv.showcase_stop();
            }
            settings = true;
        }
        // As Settings › Screen & sound › Lower screen does it (`set_second_screen_mode`): at once, kept.
        if s.lower_screen != self.second_screen_mode() {
            self.set_second_screen_mode(s.lower_screen);
            settings = true;
        }
        // As Settings › Look › Cozy extras › Desk charge mode does it (`switch_extra`): at once, kept.
        if s.desk_charge != pocket_ui::cozy_extras::on(pocket_ui::cozy_extras::Extra::DeskCharge) {
            self.switch_extra(pocket_ui::cozy_extras::Extra::DeskCharge);
        }
        // As Settings › Look › Cozy extras › Companion does it: the room made again, the lower screen too, kept.
        if s.companion != self.companion {
            self.companion = s.companion;
            self.cabinet.room_changed();
            self.second_redraw();
            settings = true;
        }
        // As Settings › Look › Theme does it (`step_colours`): painted from the next frame on, kept.
        if s.colours != pocket_ui::palette::colours() {
            pocket_ui::palette::set_colours(s.colours);
            self.cases_look_changed();
            settings = true;
        }
        // As Settings › Screen & sound › While playing does it: kept for the next game start.
        if s.lower_play != self.lower_play {
            self.lower_play = s.lower_play;
            settings = true;
        }
        // As Settings › Screen & sound › Headphone pause does it: applied at once and kept.
        if s.headphone_pause != self.headphone_pause {
            self.headphone_pause = s.headphone_pause;
            pocket_ui::audio::set_headphone_pause(s.headphone_pause);
            settings = true;
        }
        // As Settings › Look does it (`finish_setup`): Home in the new look from its first row, kept.
        if s.theme != self.theme {
            self.theme = s.theme;
            if self.dock_active() {
                let _ = self.dock.edit_theme(&mut self.dock_cfg, self.theme);
            }
            self.cases_look_changed();
            // Easy has no per-console or crate screens on top of Home.
            if self.big_on() {
                self.screen = super::Screen::Home;
            }
            self.rebuild();
            if self.screen == super::Screen::Home {
                self.sel = super::Item::first_row(&self.items);
                self.prev_sel = self.sel;
            }
            settings = true;
        }
        // As Settings › Look › Cozy extras › Pocket TV does it: from the next idle minutes on, kept.
        let mut tv = self.pocket_tv.config();
        if s.pocket_tv != tv.mode {
            tv.mode = s.pocket_tv;
            self.pocket_tv.set_config(tv, std::time::Instant::now());
            settings = true;
        }
        if settings {
            self.save_settings();
        }
    }

    /// Settings → Tour: six basics and Big text, from the first.
    pub(crate) fn open_tour(&mut self) {
        self.tour.cards = Some(Cards::new(Mode::Tour, features::tour_list(), self.switches(), self.tour.later.clone()));
    }

    /// The Tour's value in the Settings list.
    pub(crate) fn tour_list_value(&self) -> String {
        ">".to_string()
    }

    /// The running version for the update tour and first-start `seen_version` (in mock runs `POCKETUI_NEW_IN` stands
    /// in for a newer build, so fresh installs and upgrades both see the same mocked release version).
    pub(crate) fn tour_current_version(&self) -> String {
        std::env::var_os("POCKETUI_MOCK")
            .and_then(|_| std::env::var("POCKETUI_NEW_IN").ok())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| update::app_version().to_string())
    }

    /// Called as the loop goes idle: once per run, on the shelf with nothing over it (not over a game that On start
    /// continued, not over Settings), notes this version and shows its new cards if it has any.
    pub(crate) fn tour_tick(&mut self) {
        if self.tour.checked || !self.start_work.settled() || !self.onboarded || self.kids_live() {
            return;
        }
        // The shelf with nothing over it (`app_where`), and no game starting from it.
        let busy = !self.shelf_alone() || self.launch_at.is_some();
        if busy {
            return;
        }
        self.tour.checked = true;
        let current = self.tour_current_version();
        if !features::unseen(self.tour.seen_version.as_deref(), &current) {
            return;
        }
        let due: Vec<usize> = features::due_all(self.tour.seen_version.as_deref(), &current).into_iter().filter(|&i| self.tour_offers(i)).collect();
        println!("new in {current}: {} features (last seen {:?})", due.len(), self.tour.seen_version);
        // Noted before it shows: never more than once, also if the Pocket goes off with the tour open.
        self.tour.seen_version = Some(current.clone());
        self.save_settings();
        if let Some(tour) = UpdateTour::new(&current, &due, self.switches()) {
            self.tour.update = Some(tour);
            self.tour.shown_this_run = true;
            // The shelf's touch targets go with it: a tap on its START hint that lands before the cards' first frame must
            // not become the Real box pictures card's START.
            self.hits.clear();
            // And a finger already down drops its gesture: its lift is not a tap on the cards.
            self.touch_rec.reset();
            self.request_redraw();
            self.second_redraw();
        }
    }

    pub(crate) fn tour_input(&mut self, b: Button) {
        if let Some(tour) = self.tour.update.as_mut() {
            let before = tour.lower_preview();
            let out = tour.press(b);
            if let Some(s) = tour.take_switches() {
                self.adopt_switches(&s);
            }
            if matches!(out, Out::Done | Out::Back) {
                self.tour.update = None;
                self.second_redraw();
                return;
            }
            if self.tour.update.as_ref().map(|t| t.lower_preview()) != Some(before) {
                self.second_redraw();
            }
            return;
        }
        let Some(cards) = self.tour.cards.as_mut() else { return };
        let out = cards.press(b);
        let switches = cards.take_switches();
        let later = (cards.later != self.tour.later).then(|| cards.later.clone());
        if let Some(s) = switches {
            self.adopt_switches(&s);
        }
        if let Some(later) = later {
            self.tour.later = later;
            self.save_settings();
        }
        if matches!(out, Out::Done | Out::Back) {
            self.tour.cards = None;
        }
    }

    pub(crate) fn paint_tour(&mut self, c: &mut Canvas) {
        // A choice whose picture is the player's own Home with the value chosen (`update_tour::LIVE`, Seasons): made in the
        // frame the choice changes, so the picture never shows the value before (`tour_live_preview`).
        let stamp = self.tour_live_stamp();
        if let Some(tour) = self.tour.update.as_mut() {
            tour.live_for(stamp);
        }
        let wants = self.tour.update.as_ref().map(|t| t.wants_live()).unwrap_or_default();
        for (i, v) in wants {
            let img = self.tour_live_preview(i, v);
            if let Some(tour) = self.tour.update.as_mut() {
                tour.give_live(i, v, img);
            }
        }
        let hits = if let Some(tour) = self.tour.update.as_mut() {
            tour.paint(c, &mut self.text)
        } else if let Some(cards) = self.tour.cards.as_mut() {
            cards.paint(c, &mut self.text)
        } else {
            return;
        };
        self.hits.clear();
        let rows = hits.choices.len();
        for (area, i) in hits.choices {
            self.hits.row(area, i);
        }
        for (area, b) in hits.buttons {
            self.hits.button(area, b);
        }
        if rows > 0 {
            self.hits.list(hits.sel, rows, 0.0, 102.0);
        }
    }

    /// Whether the update tour offers registry feature `i` in the look in use: Seasons only in the Cabinet, where On
    /// shows the wreath, the candles and the garland; in the Shelf look On and Lights only both show the string of lights
    /// (a choice that changes nothing on its picture read as a broken preview), and Split and Easy show
    /// no decorations. Settings › Look › Seasons stays in every look.
    fn tour_offers(&self, i: usize) -> bool {
        features::FEATURES.get(i).is_some_and(|f| match f.id {
            "seasons" => self.theme == super::Theme::Cabinet,
            // For a handheld from before the Cabinet was the start look: one that has it already is not asked.
            "look_100" => self.theme != super::Theme::Cabinet,
            // Already on Firefly (a test build of this version): nothing to choose.
            "firefly" => pocket_ui::palette::colours() != pocket_ui::palette::Colours::Firefly,
            // The covers grew on 4:3 screens under 1000 lines only.
            "box_art_110" => {
                let (w, h) = self.screen_size();
                w * 3 == h * 4 && h < 1000
            }
            "pocket_media_110" => crate::app_media::offered(),
            _ => true,
        })
    }

    /// What the tour's pictures of Home are painted from (`UpdateTour::live_for`): the library's shelves and games, the
    /// screen, the look, the style, the type size, the language and the season. A few numbers a frame while the tour is
    /// open (a library read again with exactly the same counts keeps the pictures: rare, and only until the tour closes).
    fn tour_live_stamp(&self) -> u64 {
        let games: usize = self.systems.iter().map(|s| s.games.len()).sum();
        let (w, h) = self.screen_size();
        let parts = [
            self.items.len() as u64,
            self.systems.len() as u64,
            games as u64,
            self.recents.list.len() as u64,
            w as u64,
            h as u64,
            self.theme as u64,
            pocket_ui::font_style::get() as u64,
            pocket_ui::type_scale::get() as u64,
            pocket_ui::i18n::current() as u64,
            // the season (a tour left open over midnight into another one)
            pocket_ui::seasons::now().map_or(0, |s| s as u64 + 1),
        ];
        parts.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, x| (h ^ x).wrapping_mul(0x0100_0000_01b3))
    }

    /// What the cards show, for the redraw, haptics and sounds checks.
    pub(crate) fn tour_mark(&self) -> Option<(usize, usize, usize)> {
        self.tour.update.as_ref().map(|t| t.mark()).or_else(|| self.tour.cards.as_ref().map(|c| c.mark()))
    }

    /// `--snapshot tour[:<basic id>[:<keys>]]`: Settings → Tour at that card (the first without one), then the keys
    /// (d down, u up, a, b, r R1, l L1); `--snapshot tour-new:<id>[,<id>...][:<keys>]`: the update tour of those features
    /// (keys d u l r a b s, on the tour only: nothing is saved); `tour-card:<id>[,<id>...]`: the single cards of before 0.9.
    pub(crate) fn tour_snapshot(&mut self, state: &str) -> bool {
        if let Some(rest) = state.strip_prefix("tour-new:") {
            let (ids, keys) = rest.split_once(':').unwrap_or((rest, ""));
            let list: Vec<usize> = ids.split(',').filter_map(features::by_id).collect();
            self.tour.update = UpdateTour::new(update::app_version(), &list, self.switches());
            if let Some(tour) = self.tour.update.as_mut() {
                for k in keys.chars() {
                    let b = match k {
                        'd' => Button::Down,
                        'u' => Button::Up,
                        'l' => Button::Left,
                        'r' => Button::Right,
                        'a' => Button::East,
                        'b' => Button::South,
                        's' => Button::Start,
                        _ => continue,
                    };
                    if matches!(tour.press(b), Out::Done | Out::Back) {
                        break;
                    }
                }
            }
            return true;
        }
        if let Some(rest) = state.strip_prefix("tour-card:") {
            // `tour-new:<ids>[:<keys>]`, the keys as below (s START).
            let (ids, keys) = rest.split_once(':').unwrap_or((rest, ""));
            let list = ids.split(',').filter_map(features::by_id).collect();
            self.tour.cards = Some(Cards::new(
                Mode::New {
                    version: update::app_version().to_string(),
                },
                list,
                self.switches(),
                self.tour.later.clone(),
            ));
            // On the cards only: a snapshot keeps settings and downloads as they are.
            if let Some(cards) = self.tour.cards.as_mut() {
                for k in keys.chars() {
                    let b = match k {
                        'd' => Button::Down,
                        'u' => Button::Up,
                        'a' => Button::East,
                        'b' => Button::South,
                        's' => Button::Start,
                        _ => continue,
                    };
                    if matches!(cards.press(b), Out::Done | Out::Back) {
                        break;
                    }
                }
            }
            return true;
        }
        let Some(rest) = state.strip_prefix("tour").filter(|r| r.is_empty() || r.starts_with(':')) else {
            return false;
        };
        let mut parts = rest.trim_start_matches(':').splitn(2, ':');
        let (id, keys) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        self.settings_page = Some(SettingsPage::List(super::settings_row("Tour")));
        self.open_tour();
        if let (Some(cards), Some(at)) = (
            self.tour.cards.as_mut(),
            features::basic_by_id(id).or_else(|| (id == "easy_to_read").then(|| features::tour_list().len() - 1)),
        ) {
            cards.show(at);
        }
        for k in keys.chars() {
            let b = match k {
                'd' => Button::Down,
                'u' => Button::Up,
                'a' => Button::East,
                'b' => Button::South,
                'r' => Button::R1,
                'l' => Button::L1,
                _ => continue,
            };
            self.tour_input(b);
        }
        true
    }
}
