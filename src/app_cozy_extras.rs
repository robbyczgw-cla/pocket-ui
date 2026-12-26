//! Part of the pocket-ui binary: Settings → Look → Cozy extras (`pocket_ui::cozy_extras` has the switches). A list of
//! switches in the Settings style, one per extra you see (`Extra::PAGE_ROWS`), followed by Lived-in shelf (`App::lived_in`,
//! Shelf layout only, starts Off), the GBA console-model choice and the names of the consoles sold under regional names
//! (`region_pairs`: Mega Drive / Genesis, SNES / Super Famicom, NES / Famicom, PC Engine / TurboGrafx-16); the selected
//! one's line under the list, with the looks it is seen in. Playful cases and old-TV switch-on came here from Sound & feel
//! with the tree of 2026-11-13; case sounds is a row of Screen & sound.
//!
//! A switch takes effect at once (an atomic, read where the extra is drawn or heard) and is saved at once with the
//! other settings. Nothing here reads a file or starts work.

use pocket_ui::cozy_extras::{self, Extra, Needs};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::*;
use pocket_ui::settings::Animations;
use pocket_ui::text::Face;
use pocket_ui::touch::Area;

use super::{settings_row, window_start, App, SettingsPage, CANCEL, CONFIRM, NU_BTN_PAD, NU_PAD};

/// The name in the Settings list, to come back to.
pub(crate) const SETTINGS_NAME: &str = "Cozy extras";
/// The Shelf look's rows as a real shelf: some cases lean, a few lie on a stack (`pocket_ui::lived_in`).
pub(crate) const LIVED_IN_NAME: &str = "Lived-in shelf";
pub(crate) const LIVED_IN_LINE: &str = "Shelf layout: some cases lean, a few lie on a small stack, like a shelf at home.";
pub(crate) const GBA_MODEL_NAME: &str = "GBA console";
pub(crate) const PET_NAME: &str = "Companion";
/// The Companion row's line while it is Off: the rest of the room stays.
pub(crate) const PET_OFF_LINE: &str = "No pet on your shelves or the desk. Your other decorations stay.";
pub(crate) const TV_PLAYED_NAME: &str = "Played games on TV";
/// Shelf props' line while it is on and no picture was found (`shelf_props`): where to put them.
pub(crate) const SHELF_PROPS_EMPTY: &str = "No props found yet. Put PNG pictures in pocket-ui/shelf-props inside your games folder, then switch this off and on.";
pub(crate) const TV_PLAYED_LINE: &str = "For games you already played, show where you left off or the same Playing view as unplayed games.";

fn rows() -> Vec<Extra> {
    Extra::shown()
}

/// The consoles sold under regional names, after the GBA console (`region_pairs`): Mega Drive / Genesis and the others.
fn name_rows() -> Vec<&'static pocket_ui::region_pairs::Pair> {
    pocket_ui::region_pairs::rows().collect()
}

/// The page's rows: the extras, Lived-in shelf, the GBA console, the console names, Played games on TV, Companion and Pocket TV.
fn page_len() -> usize {
    rows().len() + 2 + name_rows().len() + 3
}

/// Index of the Pocket TV row on the Cozy extras page (used when returning with B from `SettingsPage::PocketTv`).
pub(crate) fn pocket_tv_row_index() -> usize {
    page_len() - 1
}

impl App {
    fn request_pet_awake_prewarm(&self) {
        let proxy = self.proxy.clone();
        pocket_ui::room_props::Pet::request_awake_prewarm(move || {
            let _ = proxy.send_event(super::UserEvent::PetAwake);
        });
    }

    pub(crate) fn open_cozy_extras(&mut self) -> Option<SettingsPage> {
        self.request_pet_awake_prewarm();
        Some(SettingsPage::CozyExtras(0))
    }

    /// The first start's "How cozy should it be?" (`cozy_level`): Game start animation (the Lived-in shelf off) and the cozy
    /// extras as the level sets them, used at once and kept; each stays switchable on its own in Settings › Look.
    pub(crate) fn adopt_cozy(&mut self, level: pocket_ui::cozy_level::CozyLevel) {
        let c = level.apply(cozy_extras::get());
        self.animations = Some(c.animations);
        pocket_ui::motion::set_cozy(self.cozy());
        if self.lived_in != c.lived_in {
            self.lived_in = c.lived_in;
            self.forget_shelf_row();
        }
        cozy_extras::set(c.extras);
        for e in Extra::ALL {
            self.cozy_extras_changed(e);
        }
        self.save_settings();
        println!("first start: {} ({:?}, lived-in {})", level.name(), c.animations, c.lived_in);
    }

    /// Whether what extra `e` needs elsewhere is on.
    pub(crate) fn cozy_need_met(&self, n: Needs) -> bool {
        match n {
            Needs::Sounds => self.sound.on,
            Needs::CozyFull => self.animations_in_use() == Animations::Cozy && pocket_ui::motion::level() == pocket_ui::motion::Motion::Full,
            Needs::MotionFull => pocket_ui::motion::level() == pocket_ui::motion::Motion::Full,
        }
    }

    /// Extra `e` the other way, used and saved at once: from the page or Screen & sound's row.
    pub(crate) fn switch_extra(&mut self, e: Extra) {
        let mut x = cozy_extras::get();
        x.set(e, !x.get(e));
        cozy_extras::set(x);
        self.cozy_extras_changed(e);
        self.save_settings();
    }

    /// The line under extra `e` (`line` its own): what keeps it from showing, while another switch does and it is on,
    /// else the row's own line (Playful cases: that it follows Animations until switched).
    pub(crate) fn extra_row_line(&self, e: Extra, line: &'static str) -> &'static str {
        // Trophies on with no cup yet: where they come from, never an empty shelf without a word.
        if e == Extra::Trophies && cozy_extras::on(e) && self.cabinet.room.cups_known_empty() {
            return if self.achievements.shown().is_some_and(|a| a.signed_in()) {
                "No cups yet: they come with your first achievement in a game."
            } else {
                "Shows once you sign in: Settings › Playing › RetroAchievements."
            };
        }
        // Shelf props on with no picture read: where they go, never an empty shelf without a word.
        if e == Extra::ShelfProps && cozy_extras::on(e) && pocket_ui::shelf_props::is_empty() {
            return SHELF_PROPS_EMPTY;
        }
        match e.needs().filter(|n| cozy_extras::on(e) && !self.cozy_need_met(*n)) {
            Some(n) => n.note(),
            None => cozy_extras::row_line(e, &cozy_extras::get(), line),
        }
    }

    /// A key on the page: A, Left or Right switch the selected extra, used and saved at once.
    pub(crate) fn cozy_extras_input(&mut self, sel: usize, b: Button) -> Option<SettingsPage> {
        let list = rows();
        let len = page_len();
        let sel = sel.min(len - 1);
        match b {
            Button::Up => return Some(SettingsPage::CozyExtras((sel + len - 1) % len)),
            Button::Down => return Some(SettingsPage::CozyExtras((sel + 1) % len)),
            b if b == CANCEL => return Some(SettingsPage::List(settings_row(SETTINGS_NAME))),
            _ => {}
        }
        if sel == len - 1 {
            if b == CONFIRM {
                return self.open_pocket_tv_settings();
            }
            return Some(SettingsPage::CozyExtras(sel));
        }
        if b == CONFIRM || matches!(b, Button::Left | Button::Right) {
            if let Some(e) = list.get(sel) {
                self.switch_extra(*e);
            } else if sel == list.len() {
                self.lived_in = !self.lived_in;
                self.forget_shelf_row();
                self.save_settings();
            } else if let Some(pair) = sel.checked_sub(list.len() + 2).and_then(|i| name_rows().get(i).copied()) {
                pocket_ui::region_pairs::step(pair, if b == Button::Left { -1 } else { 1 });
                self.console_names_changed();
                self.save_settings();
            } else if sel == list.len() + 1 {
                pocket_ui::system_art::set_gba_model(pocket_ui::system_art::gba_model().next());
                self.console_look_changed();
                self.save_settings();
            } else if sel == len - 2 {
                self.companion = self.companion.step(b == Button::Left);
                self.cabinet.room_changed();
                self.second_redraw();
                self.save_settings();
            } else {
                let next = pocket_ui::look_settings::tv_played().toggled();
                pocket_ui::look_settings::set_tv_played(next);
                self.cabinet.tv.pictures_changed();
                if next == pocket_ui::look_settings::TvPlayed::Saved {
                    self.cabinet.tv.showcase_stop();
                }
                self.save_settings();
            }
        }
        Some(SettingsPage::CozyExtras(sel))
    }

    /// A console's name changed (`region_pairs`): the shelves show it at once, the list is read again for its order, and the
    /// launch pictures follow (the SNES's US console).
    pub(crate) fn console_names_changed(&mut self) {
        pocket_ui::library::name_region_pairs(&mut self.systems);
        self.console_look_changed();
        self.library_rescan("console names");
    }

    /// What was made with the old switch and is kept is made again: the cases' pictures (stickers), the box's disc.
    fn cozy_extras_changed(&mut self, e: Extra) {
        // Progress from saves: the box's back is made again (without or with its line); the shelf's meta lines, the card and
        // "Where was I?" ask `App::case_progress` each time they are painted.
        if matches!(e, Extra::Stickers | Extra::PrintedDiscs | Extra::ShrinkWrap | Extra::ProgressFromSaves) {
            self.cases_look_changed();
        }
        if e == Extra::Decorations {
            self.cases_look_changed();
            self.cabinet.room_changed();
            self.second_redraw();
        }
        // Trophies: the Cabinet's shelves are made again (its Trophies shelf comes or goes); the room's cups are read again.
        if e == Extra::Trophies {
            self.cabinet.dirty = true;
            // Switched off while on its shelf: back to Home, as the shelf goes.
            if !cozy_extras::on(e) && self.screen == super::Screen::Trophies {
                self.screen = super::Screen::Home;
                self.rebuild();
            }
            // Read now, so the row can say at once when there is no cup yet (`extra_row_line`).
            self.room_earned();
        }
        // The TV playing the game switched off: a run on the glass ends now (on, it starts after the next rest).
        if e == Extra::TvPlaysGame && !cozy_extras::on(e) {
            self.cabinet.tv.showcase_stop();
        }
        if e == Extra::DeskCharge && !cozy_extras::on(e) {
            let now = std::time::Instant::now();
            let was_on = self.desk_dock.is_active();
            self.desk_dock.exit(now);
            if was_on {
                self.leds_desk_charge_changed(now);
            }
        }
        // Shelf props switched on: the folders are read again off the UI thread, so pictures copied since the start show.
        if e == Extra::ShelfProps && cozy_extras::on(e) {
            self.read_shelf_props();
        }
        // Letter tabs switched: rebuild the cached shelf row right away so divider tabs appear or vanish immediately.
        if e == Extra::LetterTabs {
            self.forget_shelf_row();
        }
    }

    /// Reads the `shelf-props` folders in the background (`shelf_props::load_for_data_dir`); a frame follows when the
    /// set changed (`UserEvent::ShelfProps`).
    pub(crate) fn read_shelf_props(&self) {
        let proxy = self.proxy.clone();
        pocket_ui::shelf_props::load_for_data_dir(self.data_dir.clone(), move || {
            let _ = proxy.send_event(super::UserEvent::ShelfProps);
        });
    }

    /// Where the page's switches stand: a change is what the menu sounds and haptics answer.
    pub(crate) fn cozy_extras_mark(&self) -> (cozy_extras::Extras, bool, pocket_ui::system_art::GbaModel, std::collections::BTreeMap<String, String>, pocket_ui::look_settings::TvPlayed, pocket_ui::room_props::Pet) {
        (cozy_extras::get(), self.lived_in, pocket_ui::system_art::gba_model(), pocket_ui::region_pairs::chosen(), pocket_ui::look_settings::tv_played(), self.companion)
    }

    pub(crate) fn paint_cozy_extras(&mut self, c: &mut Canvas, sel: usize) {
        c.clear(pal().void);
        let (pad, row, font) = (NU_PAD, pocket_ui::type_scale::row(66, 36), 36u32);
        self.sheet_header(c, SETTINGS_NAME);
        let (top, right) = (pocket_ui::kit::header_bottom(c.h) + 12, c.w - pad);
        let list = rows();
        let names = name_rows();
        let len = page_len();
        let sel = sel.min(len - 1);
        let x = cozy_extras::get();
        let pair_at = |i: usize| i.checked_sub(list.len() + 2).and_then(|i| names.get(i).copied());
        let tv_played_row = list.len() + 2 + names.len();
        let pet_row = len - 2;
        let pocket_tv_row = len - 1;
        // The selected row's line and the looks it is seen in, under the list over the hints.
        let desc = match list.get(sel) {
            None if sel == list.len() => LIVED_IN_LINE.to_string(),
            None if sel == pocket_tv_row => pocket_ui::pocket_tv::BLURB.to_string(),
            None if sel == pet_row => if self.companion.animal().is_none() {
                PET_OFF_LINE
            } else if self.companion.visible().is_some() {
                "Choose a pet for the Firefly shelves and the desk."
            } else {
                "Turn on Decorations to see your pet."
            }.to_string(),
            None if sel == tv_played_row => format!("{TV_PLAYED_LINE}\nCabinet look only."),
            None if pair_at(sel).is_some() => pair_at(sel).map_or("", |p| p.blurb).to_string(),
            None => "Choose the GBA console: Game Boy Advance or Game Boy Advance SP. Changes its picture everywhere and its cartridge slot at launch.".to_string(),
            // Playful cases and old-TV switch-on say what keeps them from showing (Animations, Motion), as their rows did.
            Some(e) => match e.only() {
                Some(only) => format!("{}\n{only}", self.extra_row_line(*e, e.blurb())),
                None => self.extra_row_line(*e, e.blurb()).to_string(),
            },
        };
        let hints: &[(&str, &str)] = if sel == pocket_tv_row {
            &[("B", "Back"), ("A", "Open")]
        } else {
            &[("B", "Back"), ("A", "Change")]
        };
        let _ = pocket_ui::kit::footer(c, &mut self.text, &mut self.hits, hints, &desc, 4, pal().text);
        let foot = pocket_ui::kit::footer_reserved_top(c.h, 4);
        let visible = (((foot - 12 - top) / row).max(1) as usize).min(len);
        let first = window_start(sel, visible, len);
        for i in first..(first + visible).min(len) {
            let y = top + (i - first) as i32 * row;
            self.hits.row(Area::new(pad, y, right - pad, row), i);
            let (label, v, is_page) = match (list.get(i), pair_at(i)) {
                (Some(e), _) => (e.label(), pocket_ui::settings_values::on_off(x.get(*e)), false),
                (None, _) if i == list.len() => (LIVED_IN_NAME, pocket_ui::settings_values::on_off(self.lived_in), false),
                (None, _) if i == pocket_tv_row => (pocket_ui::pocket_tv::TITLE, self.pocket_tv.config().mode.label(), true),
                (None, _) if i == pet_row => (PET_NAME, self.companion.label(), false),
                (None, _) if i == tv_played_row => (TV_PLAYED_NAME, pocket_ui::look_settings::tv_played().label(), false),
                (None, Some(p)) => (p.row, pocket_ui::region_pairs::name_of(p).label, false),
                (None, None) => (GBA_MODEL_NAME, pocket_ui::system_art::gba_model().label(), false),
            };
            let shown = if is_page {
                pocket_ui::settings_values::page(v)
            } else if i == sel {
                format!("‹ {v} ›")
            } else {
                v.to_string()
            };
            // The name gives way to the value; both stay inside the row (German, Large text, 640x480).
            let vw = self.text.width(Face::Body, font, &shown);
            let name = self.text.fit(Face::Body, font, label, right - pad - 2 * NU_BTN_PAD - vw - 24);
            let base = pocket_ui::kit::row_label(c, &mut self.text, (pad, y, right - pad, row), font, &name, i == sel);
            let used = pocket_ui::kit::row_value(c, &mut self.text, font, right - NU_BTN_PAD, base, &shown, i == sel);
            if let Some(pet) = self.companion.animal().filter(|_| i == pet_row) {
                if let Some(sprite) = pet.awake_cached() {
                    let start = pad + NU_BTN_PAD + self.text.width_plain(Face::Body, font, &name) + 12;
                    let end = right - NU_BTN_PAD - used - 12;
                    let step = pocket_ui::scaled_layout::step() as i32;
                    let k = ((row - 6) / sprite.h as i32).min((end - start) / sprite.w as i32) / step * step;
                    if k > 0 {
                        pocket_ui::year_shelf::paint_sprite(c, sprite, end - sprite.w as i32 * k, y + (row - sprite.h as i32 * k) / 2, k, false, 0);
                    }
                } else {
                    self.request_pet_awake_prewarm();
                }
            }
        }
        pocket_ui::kit::scrollbar(c, top, visible as i32 * row, first, visible, len);
        self.hits.list(sel, len, 0.0, row as f32);
    }

    /// `cozy[:<row>][:<keys off>][:<presses>]` for the screenshots and the journey test: the page at a row with the
    /// extras named by key (comma separated) switched away from their start, e.g. `cozy:2:cabinet_tv,case_sounds`
    /// (none named: as settings.json has them), then the presses `u`, `d`, `l`, `r`, `a`, `b` handled as on the
    /// device, which save what they switch (`cozy:0::dda`).
    pub(crate) fn cozy_extras_snapshot(&mut self, state: &str) -> bool {
        let Some(rest) = state.strip_prefix("cozy") else { return false };
        if !rest.is_empty() && !rest.starts_with(':') {
            return false;
        }
        let mut parts = rest.trim_start_matches(':').split(':');
        let row: usize = parts.next().and_then(|r| r.parse().ok()).unwrap_or(0);
        let off: Vec<&str> = parts.next().unwrap_or_default().split(',').filter(|k| !k.is_empty()).collect();
        if !off.is_empty() {
            let mut x = cozy_extras::Extras::default();
            for e in Extra::ALL.into_iter().filter(|e| off.contains(&e.key())) {
                x.set(e, !e.default_on());
            }
            cozy_extras::set(x);
        }
        let presses = parts.next().unwrap_or_default();
        // Optional fourth field: paint a hardware view before changing the model and return
        // to it afterwards. This exercises the player's warm case/icon caches in one App.
        let warm = parts.next().filter(|look| ["shelf", "cabinet", "split"].contains(look));
        if let Some(look) = warm {
            self.shelf_snapshot(&format!("gba:{look}"));
            let (w,h) = super::snapshot_dims();
            let mut buf = vec![0; (w*h) as usize];
            self.paint(&mut Canvas::new(&mut buf,w,h));
        }
        let mut page = SettingsPage::CozyExtras(row);
        for key in presses.chars() {
            let b = match key {
                'u' => Button::Up,
                'd' => Button::Down,
                'l' => Button::Left,
                'r' => Button::Right,
                'a' => CONFIRM,
                'b' => CANCEL,
                _ => continue,
            };
            page = match page {
                SettingsPage::CozyExtras(sel) => self.cozy_extras_input(sel, b).unwrap_or(page),
                other => other,
            };
        }
        if let Some(look) = warm {
            self.shelf_snapshot(&format!("gba:{look}"));
            self.settings_page = None;
        } else {
            self.companion.prewarm_awake_one();
            self.settings_page = Some(page);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The switches you see or that move, playful cases and old-TV switch-on among them (the tree of 2026-11-13), no
    /// links to rows elsewhere; case sounds stays beside Sounds.
    #[test]
    fn the_page_has_the_extras_you_see_and_nothing_else() {
        let r = rows();
        assert_eq!(r, Extra::PAGE_ROWS.to_vec());
        assert!(r.contains(&Extra::Playful) && r.contains(&Extra::CrtOn) && !r.contains(&Extra::CaseSounds));
        // Twelve switches since Sealed new games, Progress from saves and the TV playing the game (14.11.2026), fourteen
        // with the TV's switch-off and evening glow (19.11.2026; the Window and the power switch taken off again), sixteen
        // with Handheld switch-on and Power lights, seventeen with Trophies (05.12.2026), eighteen with Soft lamp light (0.9);
        // the page scrolls.
        assert!(r.len() <= 20);
        assert!(r.iter().all(|e| e.home() == pocket_ui::cozy_extras::Home::Page));
    }
}
