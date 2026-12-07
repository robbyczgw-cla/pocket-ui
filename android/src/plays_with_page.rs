//! Settings → Plays with in the phone layout. Every system that has pocket-ui's own player and an emulator app on the
//! phone that pocket-ui knows (`EmulatorIntents.java`) gets a row: A steps through the own player and the installed
//! apps. DS also offers the two bundled cores, the Game Boys armGBA beside their usual core (Game Boy Advance: armGBA is the default, mGBA by name). A game of a system set to an app starts there like the systems that have no
//! player of ours (play time, shelf, start picture and the way back as ever); Continue and the pause menu are the
//! app's then, and the page says so in words above the rows.
//!
//! Later, with testers' numbers: a weak device could suggest the app for a heavy system here (`Ui::plays_suggestion`
//! is the hook; it answers nothing today, so nothing is chosen for anyone).
use super::phone::{MenuRow, Room};
use super::*;

/// What stands above the rows when there is something to choose.
pub const ABOUT: &str = "Another app starts the game and brings you back here. Continue and the pause menu are then that app's own.";
/// What stands there when there is nothing to choose.
pub const NONE: &str = "Nothing to choose yet: none of your systems has another emulator app on this phone (RetroArch, PPSSPP and DuckStation work). Until then pocket-ui's own player starts every game.";
/// What stands there for the Game Boys, which offer armGBA beside their usual core.
pub const ARMGBA: &str = "armGBA plays Game Boy Advance in pocket-ui's player and is a choice for the Game Boys. Saved moments stay with their emulator; in-game saves are shared.";
/// The own player's name in a row; the apps keep the name the phone gives them.
const OWN: &str = "pocket-ui";

/// An emulator app on the phone (`pocket_ui::play_route`: the handheld view's "Runs on" page lists the same).
pub use pocket_ui::play_route::PhoneApp as App;
/// A system with our player and at least one app to play it with.
struct Offer {
    system_id: String,
    system: String,
    apps: Vec<App>,
}
#[derive(Default)]
pub struct PlaysUi {
    /// The apps on the phone by emulator profile (`Game::profile`), as the host last read them.
    installed: std::collections::HashMap<String, Vec<App>>,
    offers: Vec<Offer>,
    /// Each own-player system of the library and its profile: what the host asks the phone about.
    profiles: Vec<(String, String, String)>,
}

use pocket_ui::play_route::short;

impl Ui {
    /// The profiles of the library's own-player systems, comma separated: the question for `installedApps`.
    pub fn plays_profiles(&self) -> String {
        let mut profiles: Vec<&str> = self.plays.profiles.iter().map(|(_, _, p)| p.as_str()).collect();
        profiles.sort_unstable();
        profiles.dedup();
        profiles.join(",")
    }
    /// The host read the phone's apps (`installedApps`'s JSON: profile → [{p: package, l: name}]).
    pub fn set_installed_apps(&mut self, json: &str) {
        let read: std::collections::HashMap<String, Vec<serde_json::Value>> = serde_json::from_str(json).unwrap_or_default();
        self.plays.installed = read
            .into_iter()
            .map(|(profile, apps)| {
                let apps = apps
                    .iter()
                    .filter_map(|a| Some(App { package: a["p"].as_str()?.to_string(), label: short(a["l"].as_str().unwrap_or_default(), a["p"].as_str()?) }))
                    .collect();
                (profile, apps)
            })
            .collect();
        self.rebuild_plays();
    }
    /// The library or the phone's apps changed: which systems have a choice now.
    pub(super) fn rebuild_plays(&mut self) {
        let mut profiles: Vec<(String, String, String)> = Vec::new();
        if let Some(lib) = &self.library {
            for g in &lib.games {
                if super::super::bundled_core(g.system_id).is_some() && !profiles.iter().any(|(id, _, _)| id == g.system_id) {
                    profiles.push((g.system_id.to_string(), g.system.to_string(), g.profile.to_string()));
                }
            }
        }
        profiles.sort_by(|a, b| a.1.cmp(&b.1));
        self.plays.offers = profiles
            .iter()
            .filter_map(|(id, name, profile)| {
                let apps = self.plays.installed.get(profile).cloned().unwrap_or_default();
                if apps.is_empty() && pocket_ui::play_route::named_choices(id).is_empty() {return None;}
                Some(Offer { system_id: id.clone(), system: name.clone(), apps })
            })
            .collect();
        self.plays.profiles = profiles;
        // Games that stood open in our player may not be, or the other way round.
        self.frozen_stale = true;
    }
    /// The app this system plays with, when one is chosen and still on the phone; None: our own player.
    pub fn plays_in_app_of(&self, system_id: &str) -> Option<&App> {
        // One rule for both views: `pocket_ui::play_route::chosen_app`.
        let offer = self.plays.offers.iter().find(|o| o.system_id == system_id)?;
        pocket_ui::play_route::chosen_app(true, None, self.prefs.plays_with.get(system_id).map(String::as_str), &offer.apps)
    }
    pub fn plays_in_app(&self, game: &Game) -> Option<&App> {
        let offer=self.plays.offers.iter().find(|o|o.system_id==game.system_id)?;
        pocket_ui::play_route::chosen_app(true,self.prefs.plays_with_game.get(&game.key).map(String::as_str),
            self.prefs.plays_with.get(game.system_id).map(String::as_str),&offer.apps)
    }
    /// Our own player is the one that starts this system and is not yet qualified (`play_cards::experimental`).
    pub fn experimental(&self, system_id: &str) -> bool {
        play_cards::experimental(system_id) && self.plays_in_app_of(system_id).is_none()
    }
    /// The hook for suggesting an app on a weak device (needs testers' numbers first). Nothing is suggested today.
    pub fn plays_suggestion(&self, _system_id: &str) -> Option<&App> {
        None
    }
    /// The Settings row.
    pub(super) fn open_plays_with(&mut self) -> Command {
        self.navigate(Screen::PlaysWith);
        Command::None
    }
    pub(super) fn plays_rows(&self) -> Vec<MenuRow> {
        let mut rows: Vec<MenuRow> = self
            .plays
            .offers
            .iter()
            .map(|o| {
                let value = match self.plays_in_app_of(&o.system_id) {
                    Some(app) => app.label.clone(),
                    None if o.system_id=="nds"=>pocket_ui::ds::label(pocket_ui::play_route::selected_own_core("nds",false,None,self.prefs.plays_with.get("nds").map(String::as_str)).unwrap_or("melondsds")).to_string(),
                    None if self.prefs.plays_with.get(&o.system_id).map(String::as_str)==Some(pocket_ui::armgba::OWN_CHOICE) => pocket_ui::armgba::LABEL.to_string(),
                    // mGBA by name where armGBA is the Game Boy Advance default (`play_route::MGBA_CHOICE`).
                    None if self.prefs.plays_with.get(&o.system_id).map(String::as_str)==Some(pocket_ui::play_route::MGBA_CHOICE) => "mGBA".to_string(),
                    None => OWN.to_string(),
                };
                MenuRow { label: o.system.clone(), value, check: None, stepper: false }
            })
            .collect();
        rows.push(MenuRow { label: tr("Back"), value: String::new(), check: None, stepper: false });
        rows
    }
    pub(super) fn plays_words(&self) -> String {
        if self.plays.offers.is_empty() {
            return tr(NONE);
        }
        let mut about = if self.plays.offers.iter().any(|o| !o.apps.is_empty()) { tr(ABOUT) } else { String::new() };
        if self.plays.offers.iter().any(|o| o.system_id == "nds") {
            if !about.is_empty() { about.push('\n'); }
            about.push_str(&tr("DSperate and melonDS use pocket-ui's pause menu. Saved moments stay with their core; in-game saves are shared."));
        }
        if self.plays.offers.iter().any(|o| pocket_ui::armgba::is_system(&o.system_id) && pocket_ui::play_route::in_lock(pocket_ui::armgba::CORE)) {
            if !about.is_empty() { about.push('\n'); }
            about.push_str(&tr(ARMGBA));
        }
        // The word about our own player, quietly, for the listed systems it is still being tested on (a row is too
        // narrow for it beside a system's name on a phone).
        let testing: Vec<&str> = self.plays.offers.iter().filter(|o| self.experimental(&o.system_id)).map(|o| o.system.as_str()).collect();
        if testing.is_empty() {
            about
        } else {
            format!("{}\n{}", about, tr(&format!("Experimental in pocket-ui's player: {}", testing.join(", "))))
        }
    }
    pub(super) fn plays_press(&mut self, b: Button) -> Command {
        match b {
            Button::Up | Button::Left => self.move_by(-1),
            Button::Down | Button::Right => self.move_by(1),
            Button::South | Button::Start => self.navigate(if b == Button::Start { Screen::Library } else { Screen::Settings }),
            Button::East => {
                let Some(offer) = self.plays.offers.get(self.menu) else {
                    self.navigate(Screen::Settings);
                    return Command::None;
                };
                let mut choices=vec![None];
                choices.extend(pocket_ui::play_route::named_choices(&offer.system_id).into_iter().map(Some));
                choices.extend(offer.apps.iter().map(|a|Some(a.package.clone())));
                let current=self.prefs.plays_with.get(&offer.system_id);
                let at=choices.iter().position(|v|v.as_ref()==current).unwrap_or(0);
                let id=offer.system_id.clone();
                if let Some(next)=&choices[(at+1)%choices.len()] {self.prefs.plays_with.insert(id,next.clone());}
                else {self.prefs.plays_with.remove(&id);}
                // The shelf's Continue row and the cases that stand open follow the player that starts the game now.
                self.frozen_stale = true;
                self.cards.clear();
                return Command::Persist;
            }
            _ => (),
        }
        Command::None
    }
    /// The words, whole, then the rows in the room that is left (they scroll when a big type leaves little).
    pub(super) fn paint_plays_with(&mut self, c: &mut Canvas, text: &mut Text, room: Room) {
        let w = c.w - 2 * room.margin;
        let words = self.plays_words();
        let mut y = room.top + self.d(4.0);
        // The words get the room the rows can spare (`words_limit`), as on Licences and Saves.
        let (lines, size, step, most) = self.words_lines(text, &room, &words, w);
        for line in lines.iter().take(most) {
            text.draw(c, Face::Body, size, room.margin, y + size as i32, pal().dust, line);
            y += step;
        }
        self.cut.extend(lines.iter().skip(most).cloned());
        self.target(Area::new(room.margin, room.top, w, y - room.top), &words.replace('\n', " "), Action::Label);
        let rows = self.plays_rows();
        self.paint_menu_phone(c, text, Room { top: y + self.d(6.0), ..room }, rows);
    }
}
