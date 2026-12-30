//! What the shelf lists, which hints its bottom bar shows, and what START does there.
//!
//! Settings is a button, not an entry: START opens it. The list is the same in every look (Shelf, Minimal, Split, Cards): they only paint `Item`s differently.

use crate::pad::Button;

/// Only an unfinished introduction has a value in settings.json.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FirstGameTip {
    Details,
    Status,
    Options,
}

impl FirstGameTip {
    /// The bar keeps Play or Open and Back. The 3D box turns with the arrows. `shelves`: what Up and Down go to on the shelf
    /// (`App::shelf_tip_shelves`), None where they do something else.
    pub(crate) fn hints(self, boxed: bool, play: &'static str, shelves: Option<&'static str>) -> Vec<(&'static str, &'static str)> {
        let action = match self {
            Self::Details => ("X", "See game details"),
            Self::Status => ("Y", "Set status and stars"),
            Self::Options => ("START", "Options and emulator"),
        };
        let mut hints = vec![action, ("B", "Skip tips"), ("A", play)];
        if boxed && self == Self::Status {
            hints.push(("< >", "Turn over"));
        } else if let Some(to) = shelves {
            hints.push(("Up/Down", to));
        }
        hints
    }
}

/// The name of Home's one-press entry, in one place (a rename is this line, `assets/i18n` and the docs). `feat/big-shelf`
/// calls a whole look by this name; which one keeps it is a product decision.
pub const JUST_PLAY: &str = "Just Play";
/// Its line under the name: what the press does. It is no second Continue.
pub const JUST_PLAY_LINE: &str = "Picks a game for you and starts it.";
/// Its short text where a look has room for one word or two (Split's panel, a card, a spine).
pub const JUST_PLAY_SIDE: &str = "One press";

/// The Lens as a row of its own on Home (`Item::with_lens`): what it is for, then its name in Curator and the manual.
pub const LENS_ON_HOME: &str = "Find a game · Lens";
/// Its line under the name, on Home and on Curator's list.
pub const LENS_LINE: &str = "Pick by mood, time or how you like to play";

/// One entry of the shelf, the lists of a system or Favorites.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Item {
    /// Index into the recent games.
    Recent(usize),
    /// Index into the systems.
    System(usize),
    /// (system, game)
    Game(usize, usize),
    /// The starred games, on Home after the recent ones while there are any.
    Favorites,
    /// "PC streaming" (Moonlight), on Home while Moonlight is installed. An app, not a game: no pause menu,
    /// no recents, no star.
    Streaming,
    /// "Pocket Media" (`app_media`), the player's films and music, while it is installed. An app like PC streaming: none of
    /// what it plays is a game.
    Media,
    /// "Curator" on Home after Favorites: the Lens, the smart shelves and the stickers (docs/CURATOR.md).
    Curator,
    /// The Lens, first in the Curator list.
    Lens,
    /// A smart shelf (index into curator.json's shelves): in the Curator list, and on Home when pinned.
    SmartShelf(usize),
    /// A sticker (its id in library.json): in the Curator list, and on Home when pinned.
    Sticker(u32),
    /// Curator → History (`app_history`): in the Curator list; on Home when the Lens is off and something was played.
    History,
    /// A year's review: in the Curator list only (it never shows up by itself).
    Review(i32),
    /// Curator → Rediscover (`app_connections`): the games played a year ago today and those not played for a year; in
    /// the Curator list while there are any.
    Rediscover,
    /// Curator → Mystery Box (`app_mystery_box`): draw an unplayed game for a gentle 5-minute discovery try.
    MysteryBox,
    /// "Just Play" on Home (`with_just_play`): A starts a suitable game at once, nothing to choose; X shows the game first, on its
    /// card (docs/CURATOR.md "Just Play", `Index::just_play`). Not a Curator row: it goes with its own switch.
    JustPlay,
    /// "Search", the first row of Home in the list looks (`with_search`): opens the game search (`search_page`).
    Search,
    /// "Crate" on Home while Shelf space is on (`shelf_space`, `with_crate`): the games not on the shelf (`app_crate`).
    Crate,
    /// A series' shelf on Home in place of the systems while Home is by series (index into the App's series shelves,
    /// `app_series`): A opens its games, X its card.
    Series(usize),
    /// A paired RomM's game that Search found while Show games keeps it off the shelf (Downloaded): (system, game) in
    /// the App's list of those games (`romm_shelf::off_shelf`). Only its card shows it; A on the card downloads and
    /// starts it as on the shelf.
    OffShelf(usize, usize),
}

impl Item {
    /// A game/system name or a player's own sticker wording, rather than our UI copy. Not a smart shelf: its case gets
    /// the name as the shelf's heading does (`curator::lens::shelf_shown_name`), the Lens's own words translated, a
    /// name the player typed marked to stay as typed.
    pub fn title_is_name(self) -> bool {
        matches!(self, Item::Game(..) | Item::Recent(_) | Item::System(_) | Item::Sticker(_))
    }

    /// Adds the apps to Home's list: "PC streaming" after the recent games and Favorites, before the systems,
    /// when `streaming` (Moonlight is installed).
    pub fn with_apps(mut items: Vec<Item>, streaming: bool) -> Vec<Item> {
        if streaming && !items.contains(&Item::Streaming) {
            let at = items.iter().position(|i| matches!(i, Item::System(_))).unwrap_or(items.len());
            items.insert(at, Item::Streaming);
        }
        items
    }

    /// Adds "Pocket Media" the same way, after PC streaming.
    pub fn with_media(mut items: Vec<Item>, on: bool) -> Vec<Item> {
        if on && !items.contains(&Item::Media) {
            let at = items.iter().position(|i| matches!(i, Item::System(_))).unwrap_or(items.len());
            items.insert(at, Item::Media);
        }
        items
    }

    /// Adds Curator's rows to Home's list: `rows` (the Curator row, then pinned shelves and stickers) right after
    /// Favorites, or after the recent games when there is no Favorites row. `top` (the list looks): the Curator row
    /// itself goes first instead, above Search and Continue, where it is seen at once (docs/DESIGN.md "Home
    /// panels"); Home still opens on Continue (`first_row`). The cabinet keeps it as a shelf after Favorites.
    pub fn with_curator(mut items: Vec<Item>, mut rows: Vec<Item>, top: bool) -> Vec<Item> {
        if top && rows.first() == Some(&Item::Curator) {
            rows.remove(0);
            items.insert(0, Item::Curator);
        }
        let at = items
            .iter()
            .rposition(|i| matches!(i, Item::Favorites | Item::Recent(_) | Item::Curator))
            .map_or(0, |i| i + 1);
        items.splice(at..at, rows);
        items
    }

    /// One of Curator's rows (they open a list or the Lens, they don't start anything).
    pub fn is_curator(self) -> bool {
        matches!(self, Item::Curator | Item::Lens | Item::SmartShelf(_) | Item::Sticker(_) | Item::History | Item::Review(_) | Item::Rediscover | Item::MysteryBox)
    }

    /// Puts "Search" above everything else on Home but a Curator row on top, when there are games to search
    /// (`games`). Home still opens on the row after it (`first_row`), so Continue stays one press away and Search is
    /// one press up.
    pub fn with_search(mut items: Vec<Item>, games: bool) -> Vec<Item> {
        if games && !items.contains(&Item::Search) {
            items.insert(usize::from(items.first() == Some(&Item::Curator)), Item::Search);
        }
        items
    }

    /// Puts the Lens above Just Play and Continue (after Search), when `on`: the way in while Home has no Curator row.
    /// Home still opens on the row after them (`first_row`).
    pub fn with_lens(mut items: Vec<Item>, on: bool) -> Vec<Item> {
        if on && !items.iter().any(|i| matches!(i, Item::Curator | Item::Lens)) {
            let at = items.iter().take_while(|i| **i == Item::Search).count();
            items.insert(at, Item::Lens);
        }
        items
    }

    /// Puts "Just Play" right above Continue (after Curator, Search and the Lens on top of the list looks; first on the cabinet's
    /// Continue shelf, one case left of the last game), when `on`. Home still opens on the row after it (`first_row`).
    pub fn with_just_play(mut items: Vec<Item>, on: bool) -> Vec<Item> {
        if on && !items.contains(&Item::JustPlay) {
            let at = items.iter().take_while(|i| matches!(i, Item::Curator | Item::Search | Item::Lens)).count();
            items.insert(at, Item::JustPlay);
        }
        items
    }

    /// Puts "Crate" before the systems (after the apps and Curator's rows), while Shelf space is on.
    pub fn with_crate(mut items: Vec<Item>, on: bool) -> Vec<Item> {
        if on && !items.contains(&Item::Crate) {
            let at = items.iter().position(|i| matches!(i, Item::System(_))).unwrap_or(items.len());
            items.insert(at, Item::Crate);
        }
        items
    }

    /// The row Home opens on: the one after the rows on top of it (Curator, Search, the Lens, Just Play), else the first.
    /// With nothing to continue and no star yet that is the first console (or series), past the apps, the crate, History
    /// and the year's cards before it: a new player's games come first.
    pub fn first_row(items: &[Item]) -> usize {
        let top = items.iter().take_while(|i| matches!(i, Item::Curator | Item::Search | Item::Lens | Item::JustPlay)).count();
        if matches!(items.get(top), Some(Item::Streaming | Item::Media | Item::Crate | Item::History | Item::Review(_))) {
            if let Some(console) = items.iter().position(|i| matches!(i, Item::System(_) | Item::Series(_))) {
                return console;
            }
        }
        if top < items.len() {
            top
        } else {
            0
        }
    }

    /// Home: the recent games, Favorites (once there is a starred game), then one entry per system.
    /// `systems`: the indices of the systems on the shelf (`visible_systems`).
    pub fn home(recents: impl Iterator<Item = usize>, favorites: bool, systems: impl IntoIterator<Item = usize>) -> Vec<Item> {
        recents.map(Item::Recent).chain(favorites.then_some(Item::Favorites)).chain(systems.into_iter().map(Item::System)).collect()
    }
}

/// What a tick in Settings > Games > Systems on the shelf did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toggle {
    Hidden,
    Shown,
    /// Refused: it is the last system left on the shelf.
    LastOne,
}

/// Indices (into the library's systems, given by id) of the systems the shelf shows: all but the hidden ones.
pub fn visible_systems<'a>(ids: impl Iterator<Item = &'a str>, hidden: &[String]) -> Vec<usize> {
    ids.enumerate().filter(|(_, id)| !hidden.iter().any(|h| h == id)).map(|(i, _)| i).collect()
}

/// A recent game shows on Home and in the game switcher unless its system is hidden. Favourites are not
/// filtered: a star is a choice made for that one game.
pub fn recent_shown(system: &str, hidden: &[String]) -> bool {
    !hidden.iter().any(|h| h == system)
}

/// Orders a console shelf's game indices: unchanged (A to Z) when `favourites_first` is false; when true,
/// starred games sit first (preserving A to Z order), followed by the remaining games (preserving A to Z order).
pub fn order_console_games<F>(indices: Vec<usize>, favourites_first: bool, is_favourite: F) -> Vec<usize>
where
    F: Fn(usize) -> bool,
{
    if !favourites_first {
        return indices;
    }
    let (mut favs, rest): (Vec<usize>, Vec<usize>) = indices.into_iter().partition(|&g| is_favourite(g));
    favs.extend(rest);
    favs
}

/// Where a console shelf's bookend stands: before the first game that is not a favourite, while Favourites first keeps the
/// starred ones in front of it (`order_console_games`). None when only one of the two groups is there. `favourites` says
/// of each game along the shelf whether it is starred; it is asked only up to the first that isn't.
pub fn bookend_before(favourites_first: bool, mut favourites: impl Iterator<Item = bool>) -> Option<usize> {
    if !favourites_first {
        return None;
    }
    favourites.position(|starred| !starred).filter(|&i| i > 0)
}

/// Hides `id`, or shows it again if it was hidden. `with_games`: the systems that have games; the last one of
/// them still on the shelf can't be hidden, or the shelf would be empty.
pub fn toggle_hidden(hidden: &mut Vec<String>, id: &str, with_games: &[&str]) -> Toggle {
    if let Some(i) = hidden.iter().position(|h| h == id) {
        hidden.remove(i);
        return Toggle::Shown;
    }
    let others_shown = with_games.iter().any(|s| *s != id && !hidden.iter().any(|h| h == s));
    if !others_shown {
        return Toggle::LastOne;
    }
    hidden.push(id.to_string());
    Toggle::Hidden
}

/// The key label shown for Quick settings on Home: `"BACK"` on Android handhelds (where Android intercepts the
/// physical Home key), `"HOME"` on Android TV (Guide key / remote sheet) and on Linux handhelds.
pub fn quick_settings_key_in(android: bool, tv: bool) -> &'static str {
    if android && !tv { "BACK" } else { "HOME" }
}

/// [`quick_settings_key_in`] for the active platform.
pub fn quick_settings_key() -> &'static str {
    #[cfg(target_os = "android")]
    let android = true;
    #[cfg(not(target_os = "android"))]
    let android = crate::device::android_profile();
    quick_settings_key_in(android, crate::tv_mode::on())
}

/// The key hints of the bottom bar as (key, label); `home` is false in a system's list and in Favourites.
/// `system_page`: the selected system has a console page (`consoles::for_system`).
/// For a smart shelf or sticker, `starred` says whether it is pinned to Home. `search`: SELECT opens the search here (there
/// are games to find); without it SELECT opens Recent games. The bar ranks them with `kit::SHELF_LEAD`.
pub fn hints(selected: Option<Item>, home: bool, starred: bool, system_page: bool, search: bool) -> Vec<(&'static str, &'static str)> {
    hints_with_quick_key(selected, home, starred, system_page, search, quick_settings_key())
}

/// [`hints`] with an explicit Quick settings key label (for platform-matrix tests).
pub fn hints_with_quick_key(selected: Option<Item>, home: bool, starred: bool, system_page: bool, search: bool, quick_key: &'static str) -> Vec<(&'static str, &'static str)> {
    let action = match selected {
        Some(Item::System(_) | Item::Series(_) | Item::Favorites | Item::Media | Item::Crate | Item::Search | Item::Curator | Item::Lens | Item::SmartShelf(_) | Item::Sticker(_) | Item::History | Item::Review(_) | Item::Rediscover | Item::MysteryBox) => "Open",
        Some(Item::Streaming) => "Start",
        _ => "Play",
    };
    let mut hints = vec![("A", action)];
    if !home {
        hints.push(("B", "Back"));
    } else {
        // HOME (or BACK on Android handhelds) opens the quick settings on Home (`quick::Sys`).
        hints.push((quick_key, "Quick settings"));
    }
    // A series' card (`app_series`): early, so it stays among the four the bar shows (last, it
    // gave way to SELECT).
    if let Some(Item::Series(_)) = selected {
        hints.push(("X", "Details"));
    }
    if let (Some(Item::System(_)), true) = (selected, system_page) {
        // X opens the console page (src/console_page.rs), where START chooses the emulator. Early, so it stays among the four
        // the bar shows (the way to the emulator was "extremely hidden"; last, it gave way to SELECT).
        hints.push(("X", "Details"));
    }
    if let Some(Item::JustPlay) = selected {
        // X shows the game A would start, with the reason, before it starts (`App::curator_just_play_card`).
        hints.push(("X", "Show the pick"));
        // Y opens Mystery Box (5-minute discovery mode on unplayed games).
        hints.push(("Y", "Mystery Box"));
    }
    if let Some(Item::Recent(_) | Item::Game(..)) = selected {
        // X opens the game's card (src/game_card.rs). The bar shows at most four hints (`kit::page_hints`) and drops
        // from the back of this order: A, B, HOME and START stay, then Details, then Star.
        hints.push(("X", "Details"));
        hints.push(("Y", if starred { "Unstar" } else { "Star" }));
    }
    if let Some(Item::SmartShelf(_) | Item::Sticker(_)) = selected {
        // X Options first: the one way to change, order, rename or delete a smart shelf or label, and on Home it also
        // takes it off Home (before 0.9: behind Y, a bar with four places never showed it).
        hints.push(("X", "Options"));
        hints.push(("Y", if starred { "Unpin" } else { "Pin" }));
    }
    // SELECT: a tap opens the search, holding it Recent games (`select_key`).
    hints.push(("SELECT", if search { "Search" } else { "Recent games" }));
    // Settings is not an entry of the list: START opens it (as the menu button does in NextUI).
    hints.push(("START", "Settings"));
    hints
}

/// Whether START gives way in the bar (`kit::start_yields`): on a game below Home (a console's shelf, Favourites), where
/// Y Star / Unstar matters more than Settings, which Home's bar always has.
pub fn start_yields(selected: Option<Item>, home: bool) -> bool {
    // A smart shelf or label in Curator: Options and Pin before Settings (since 0.9).
    !home && matches!(selected, Some(Item::Recent(_) | Item::Game(..) | Item::SmartShelf(_) | Item::Sticker(_)))
}

/// START pressed and let go on its own opens Settings. SELECT + START is the exit combo and START + Vol
/// is brightness, so START counts only when nothing else was pressed with it.
#[derive(Default, Debug)]
pub struct StartTap {
    armed: bool,
}

impl StartTap {
    /// A button went down on the shelf; `select_held`: SELECT was already down.
    pub fn pressed(&mut self, b: Button, select_held: bool) {
        self.armed = b == Button::Start && !select_held;
    }

    /// Something else used START as a modifier (a volume key).
    pub fn disarm(&mut self) {
        self.armed = false;
    }

    /// A button went up on the shelf: true when that was START alone, which opens Settings.
    pub fn released(&mut self, b: Button) -> bool {
        b == Button::Start && std::mem::take(&mut self.armed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Theme;

    #[test]
    fn first_game_tips_keep_the_action_and_skip_visible_and_tappable() {
        use crate::font_style::{self, FontStyle, RetroLetters};
        use crate::i18n::{self, Lang};
        use crate::scaled_layout::{Paint, ScaledFrame};
        use crate::{kit, text::Text, type_scale};
        let _pad = crate::tv_mode::for_this_thread(false);
        let mut text = Text::new();
        let mut frame = ScaledFrame::default();
        for panel in [(640, 480), (720, 720), (1024, 768), (1280, 720), (960, 720), (1920, 1080), (2560, 1600)] {
            let mut pixels = vec![0; (panel.0 * panel.1) as usize];
            let mut plain = pixels.clone();
            for lang in Lang::ALL {
                let _lang = i18n::for_this_thread(lang);
                for (font, letters) in [(FontStyle::Retro, RetroLetters::Departure), (FontStyle::Retro, RetroLetters::Pixelify), (FontStyle::Barlow, RetroLetters::Departure)] {
                    let _style = font_style::for_this_thread(font, letters);
                    for size in type_scale::TextSize::ALL {
                        type_scale::set(size);
                        for (tip, boxed, key, play) in [
                            (FirstGameTip::Details, false, Button::North, "Play"),
                            (FirstGameTip::Status, false, Button::West, "Open"),
                            (FirstGameTip::Status, true, Button::West, "Play"),
                            (FirstGameTip::Options, false, Button::Start, "Open"),
                            (FirstGameTip::Options, true, Button::Start, "Play"),
                        ] {
                            let shelves = (tip == FirstGameTip::Details).then_some("Consoles");
                            let mut hints = tip.hints(boxed, play, shelves);
                            let case = format!("{panel:?} {lang:?} {font:?} {letters:?} {size:?} {tip:?} boxed={boxed}");
                            if lang != Lang::En {
                                for (_, label) in &hints {
                                    // By its entry, not by its letters: "Consoles" is the French and Portuguese word too.
                                    assert!(lang.table().is_some_and(|t| t.exact(label).is_some()), "{case}: untranslated {label}");
                                }
                            }
                            let mut area = None;
                            frame.render_as(Paint::Native, &mut plain, panel, &mut |c| {
                                kit::fit_game_tip(&mut text, (c.w, c.h), &mut hints);
                                kit::page_hints(c, &mut text, &hints);
                            });
                            frame.render_as(Paint::Native, &mut pixels, panel, &mut |c| {
                                let hits = kit::first_game_hints(c, &mut text, tip, boxed, play, shelves);
                                for b in [key, Button::South, Button::East] {
                                    let hit = hits.iter().find(|h| h.1 == b).unwrap_or_else(|| panic!("{case}: missing {b:?}"));
                                    assert!(hit.0.x >= 0 && hit.0.x + hit.0.w <= c.w && hit.0.y + hit.0.h <= c.h, "{case}");
                                    if b == key { area = Some((hit.0, c.w, c.h)); }
                                }
                            });
                            let (a, w, h) = area.unwrap();
                            let x = |v| (v * panel.0 as i32 / w) as usize;
                            let y = |v| (v * panel.1 as i32 / h) as usize;
                            // Antialiased glyphs need not contain even one fully opaque pixel.
                            let ink_rows = (y(a.y)..y(a.y + a.h)).filter(|&row| {
                                let start = row * panel.0 as usize;
                                let span = start + x(a.x)..start + x(a.x + a.w);
                                pixels[span.clone()] != plain[span]
                            }).count();
                            assert!(ink_rows >= 5, "{case}: missing highlighted action ({ink_rows} rows)");
                            if panel == (640, 480) && font == FontStyle::Retro && letters == RetroLetters::Departure
                                && size == type_scale::TextSize::Large && lang == Lang::En {
                                assert!(ink_rows >= 14, "{case}: Large fell back to Normal ({ink_rows} rows)");
                            }
                        }
                    }
                }
            }
        }
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| format!("{i:?}")).collect()
    }

    #[test]
    fn the_shelf_list_has_no_settings_entry_in_any_look() {
        for theme in Theme::ALL {
            for favorites in [false, true] {
                let items = Item::home([0usize, 1].into_iter(), favorites, 0..3);
                let names = names(&items);
                assert!(!names.iter().any(|n| n.contains("Settings")), "{theme:?}, favorites {favorites}: {names:?}");
                assert_eq!(items.len(), 2 + favorites as usize + 3, "{theme:?}: recents, favorites, systems and nothing else");
                assert_eq!(items.last(), Some(&Item::System(2)), "{theme:?}: the last system ends the list");
            }
        }
    }

    #[test]
    fn just_play_stands_right_above_continue_and_home_still_opens_on_continue() {
        let home = Item::home([0usize, 1].into_iter(), true, 0..3);
        // List looks: Curator, Search, Just Play, then Continue.
        let list = Item::with_just_play(Item::with_search(Item::with_curator(home.clone(), vec![Item::Curator], true), true), true);
        assert_eq!(&list[..3], &[Item::Curator, Item::Search, Item::JustPlay]);
        assert_eq!(list[Item::first_row(&list)], Item::Recent(0), "Home opens on Continue, Just Play is one press up");
        assert_eq!(Item::with_just_play(list.clone(), true), list, "not twice");
        // The cabinet has no top rows: Just Play is its first case, Home opens on the one after it.
        let cab = Item::with_just_play(home.clone(), true);
        assert_eq!((cab[0], cab[Item::first_row(&cab)]), (Item::JustPlay, Item::Recent(0)));
        // Off (Curator's switch, Kids Mode): nothing changes.
        assert_eq!(Item::with_just_play(home.clone(), false), home);
        // A card with nothing else on Home: it opens on the row after Just Play, or on it when it is alone.
        assert_eq!(Item::first_row(&[Item::JustPlay]), 0);
        // The Lens by itself: between Search and Just Play, so Just Play stays one press above Continue, where Home opens.
        let list = Item::with_just_play(Item::with_lens(Item::with_search(home.clone(), true), true), true);
        assert_eq!(&list[..4], &[Item::Search, Item::Lens, Item::JustPlay, Item::Recent(0)]);
        assert_eq!(list[Item::first_row(&list)], Item::Recent(0));
        assert_eq!(Item::with_lens(list.clone(), true), list, "not twice");
        // Never beside a Curator row, whose list starts with the Lens.
        let curator = Item::with_curator(home.clone(), vec![Item::Curator], true);
        assert_eq!(Item::with_lens(curator.clone(), true), curator);
        assert_eq!(Item::with_lens(home.clone(), false), home);
    }

    /// A new player's Home opens on the first console: the Lens, Just Play, an app, the crate or History before it is no
    /// game of theirs. With a game to continue, a star or a shelf of their own it opens there.
    #[test]
    fn home_opens_on_the_first_console_while_nothing_was_played() {
        let new = |crate_on: bool, streaming: bool, rows: Vec<Item>| {
            let home = Item::with_curator(Item::with_crate(Item::with_apps(Item::home(std::iter::empty(), false, 0..3), streaming), crate_on), rows, false);
            Item::with_just_play(Item::with_lens(home, true), true)
        };
        for list in [new(false, false, vec![]), new(true, false, vec![]), new(false, true, vec![]), new(true, true, vec![Item::History, Item::Review(2026)])] {
            assert_eq!(&list[..2], &[Item::Lens, Item::JustPlay], "both stay above: {list:?}");
            assert_eq!(list[Item::first_row(&list)], Item::System(0), "{list:?}");
        }
        let by_series = [Item::Lens, Item::JustPlay, Item::Crate, Item::Series(0), Item::System(1)];
        assert_eq!(Item::first_row(&by_series), 3);
        let starred = Item::with_just_play(Item::with_crate(Item::home(std::iter::empty(), true, 0..2), true), true);
        assert_eq!(starred[Item::first_row(&starred)], Item::Favorites);
        let pinned = [Item::Curator, Item::Search, Item::JustPlay, Item::SmartShelf(0), Item::System(0)];
        assert_eq!(Item::first_row(&pinned), 3, "a shelf the player pinned to Home");
        // Apps and nothing else: the first of them.
        assert_eq!(Item::first_row(&[Item::JustPlay, Item::Streaming]), 1);
    }

    #[test]
    fn search_is_above_everything_on_home_but_home_opens_on_the_row_after_it() {
        let home = Item::home([0usize, 1].into_iter(), true, 0..3);
        let with = Item::with_search(home.clone(), true);
        assert_eq!(with[0], Item::Search);
        assert_eq!(&with[1..], &home[..], "nothing else moved");
        assert_eq!(Item::first_row(&with), 1, "Continue is selected, Search one press up");
        assert_eq!(Item::with_search(with.clone(), true), with, "not twice");
        assert_eq!(Item::with_search(home.clone(), false), home, "no games, nothing to search");
        assert_eq!(Item::first_row(&home), 0);
        assert_eq!(Item::first_row(&[Item::Search]), 0);
        assert_eq!(Item::first_row(&[]), 0);
        let hints = hints(Some(Item::Search), true, false, false, true);
        assert!(hints.contains(&("A", "Open")), "{hints:?}");
        assert!(!hints.iter().any(|(k, _)| *k == "Y" || *k == "X"), "nothing to star or show: {hints:?}");
    }

    #[test]
    fn pc_streaming_is_on_home_only_when_moonlight_is_installed() {
        for favorites in [false, true] {
            let base = Item::home([0usize, 1].into_iter(), favorites, 0..3);
            assert_eq!(Item::with_apps(base.clone(), false), base, "no Moonlight, nothing changes (favorites {favorites})");
            let with = Item::with_apps(base.clone(), true);
            assert_eq!(with.len(), base.len() + 1);
            assert_eq!(with.iter().filter(|i| **i == Item::Streaming).count(), 1);
            let at = with.iter().position(|i| *i == Item::Streaming).unwrap();
            assert_eq!(with[at - 1], if favorites { Item::Favorites } else { Item::Recent(1) }, "right after the recent games and Favorites");
            assert_eq!(with[at + 1], Item::System(0), "before the systems");
            let mut without = with.clone();
            without.remove(at);
            assert_eq!(without, base, "nothing else moved");
        }
    }

    #[test]
    fn pc_streaming_is_still_there_when_there_are_no_systems_and_not_twice() {
        assert_eq!(Item::with_apps(Vec::new(), true), vec![Item::Streaming]);
        assert_eq!(Item::with_apps(vec![Item::Recent(0)], true), vec![Item::Recent(0), Item::Streaming]);
        let once = Item::with_apps(vec![Item::System(0)], true);
        assert_eq!(Item::with_apps(once.clone(), true), once);
        assert!(Item::with_apps(Vec::new(), false).is_empty());
    }

    #[test]
    fn pc_streaming_is_started_not_played_and_cannot_be_starred() {
        let hints = hints(Some(Item::Streaming), true, false, false, true);
        assert!(hints.contains(&("A", "Start")), "{hints:?}");
        assert!(!hints.iter().any(|(k, _)| *k == "Y"), "{hints:?}");
        assert!(hints.contains(&("START", "Settings")));
    }

    #[test]
    fn curator_rows_come_right_after_favorites_or_the_recent_games() {
        let rows = vec![Item::Curator, Item::SmartShelf(0), Item::Sticker(3)];
        let with = Item::with_curator(Item::with_apps(Item::home([0usize, 1].into_iter(), true, 0..2), true), rows.clone(), false);
        assert_eq!(
            with,
            vec![Item::Recent(0), Item::Recent(1), Item::Favorites, Item::Curator, Item::SmartShelf(0), Item::Sticker(3), Item::Streaming, Item::System(0), Item::System(1)]
        );
        let no_favs = Item::with_curator(Item::home([0usize].into_iter(), false, 0..1), rows.clone(), false);
        assert_eq!(no_favs, vec![Item::Recent(0), Item::Curator, Item::SmartShelf(0), Item::Sticker(3), Item::System(0)]);
        assert_eq!(Item::with_curator(Item::home(std::iter::empty(), false, 0..1), rows.clone(), false)[0], Item::Curator, "first on a new device");
        assert_eq!(Item::with_curator(Item::home([0usize].into_iter(), true, 0..1), Vec::new(), false), Item::home([0usize].into_iter(), true, 0..1), "switched off: nothing");
        let h = hints(Some(Item::SmartShelf(0)), true, true, false, true);
        assert!(h.contains(&("A", "Open")) && h.contains(&("Y", "Unpin")) && h.contains(&("X", "Options")), "{h:?}");
        let h = hints(Some(Item::Curator), true, false, false, true);
        assert!(h.contains(&("A", "Open")) && !h.iter().any(|(k, _)| *k == "Y"), "{h:?}");
    }

    #[test]
    fn in_the_list_looks_curator_is_on_top_above_search_and_home_still_opens_on_continue() {
        let rows = vec![Item::Curator, Item::SmartShelf(0), Item::Sticker(3)];
        let home = Item::home([0usize, 1].into_iter(), true, 0..2);
        let with = Item::with_search(Item::with_curator(home.clone(), rows.clone(), true), true);
        assert_eq!(
            with,
            vec![Item::Curator, Item::Search, Item::Recent(0), Item::Recent(1), Item::Favorites, Item::SmartShelf(0), Item::Sticker(3), Item::System(0), Item::System(1)],
            "the recent games, Favorites and the pinned rows keep their places"
        );
        assert_eq!(with[Item::first_row(&with)], Item::Recent(0), "Home opens on Continue: Search one press up, Curator two");
        // No recent games and no Favorites: the pinned rows under the rows on top, then the systems.
        let fresh = Item::with_search(Item::with_curator(Item::home(std::iter::empty(), false, 0..1), rows.clone(), true), true);
        assert_eq!(fresh, vec![Item::Curator, Item::Search, Item::SmartShelf(0), Item::Sticker(3), Item::System(0)]);
        assert_eq!(Item::first_row(&fresh), 2);
        // Lens switched off (History stands on Home instead): nothing on top but Search.
        let off = Item::with_search(Item::with_curator(home.clone(), vec![Item::History], true), true);
        assert_eq!(off[..2], [Item::Search, Item::Recent(0)]);
        assert_eq!(off[4], Item::History, "after Favorites, as before");
        // Only the rows on top: open on the first.
        assert_eq!(Item::first_row(&[Item::Curator, Item::Search]), 0);
    }

    #[test]
    fn hidden_systems_leave_the_shelf_but_keep_their_index() {
        let ids = ["gb", "gba", "ports", "snes"];
        assert_eq!(visible_systems(ids.iter().copied(), &[]), vec![0, 1, 2, 3], "all on by default");
        let hidden = vec!["ports".to_string(), "gb".to_string()];
        assert_eq!(visible_systems(ids.iter().copied(), &hidden), vec![1, 3], "indices still point into the library");
        let items = Item::home([0usize].into_iter(), false, visible_systems(ids.iter().copied(), &hidden));
        assert_eq!(items, vec![Item::Recent(0), Item::System(1), Item::System(3)]);
    }

    #[test]
    fn recents_of_a_hidden_system_are_left_out_favorites_are_not_filtered() {
        let hidden = vec!["ports".to_string()];
        assert!(!recent_shown("ports", &hidden), "the switcher and Home's recent rows skip it");
        assert!(recent_shown("gba", &hidden));
        assert!(recent_shown("ports", &[]));
    }

    #[test]
    fn toggling_hides_and_shows_but_never_the_last_system() {
        let with_games = ["gba", "snes"];
        let mut hidden = Vec::new();
        assert_eq!(toggle_hidden(&mut hidden, "gba", &with_games), Toggle::Hidden);
        assert_eq!(hidden, vec!["gba".to_string()]);
        assert_eq!(toggle_hidden(&mut hidden, "snes", &with_games), Toggle::LastOne, "one system stays on the shelf");
        assert_eq!(hidden, vec!["gba".to_string()]);
        assert_eq!(toggle_hidden(&mut hidden, "gba", &with_games), Toggle::Shown);
        assert!(hidden.is_empty());
        // A hidden system that has no games any more doesn't count as one on the shelf.
        let mut hidden = vec!["psx".to_string()];
        assert_eq!(toggle_hidden(&mut hidden, "gba", &with_games), Toggle::Hidden);
        assert_eq!(toggle_hidden(&mut hidden, "snes", &with_games), Toggle::LastOne);
    }

    /// Every key a shelf answers is in its bar of four, or listed with why not (a START Settings that pushed Y Star out of
    /// every console's bar once left nothing saying how to unstar a game). The shelf ranks with `kit::SHELF_LEAD`: X
    /// first (a game's box and its back), then SELECT Search, then HOME and START.
    #[test]
    fn every_shelf_key_is_in_the_bar_or_listed() {
        // (home, key, label, why it may stay out)
        const OUT: &[(bool, &str, &str, &str)] = &[
            (true, "START", "Settings", "on a row with X, Details and Search come first; Home's other rows show it"),
            (false, "START", "Settings", "on Home's bar; below Home the game's own keys come first"),
            (true, "Y", "Star", "Details, Search and the quick settings come first"),
            (true, "Y", "Unstar", "as Star"),
            (false, "Y", "Star", "below Home Details and Search come first; wider bars add it"),
            (false, "Y", "Unstar", "as Star"),
            (true, "Y", "Pin", "on Home a smart shelf's Options (which also takes it off Home) come first"),
            (true, "Y", "Unpin", "as Pin"),
            (false, "Y", "Pin", "as on Home"),
            (false, "Y", "Unpin", "as Pin"),
            (true, "Y", "Mystery Box", "Show the pick, Search and the quick settings come first; wider bars add it and Curator also lists Mystery Box"),
            (false, "Y", "Mystery Box", "as on Home"),
        ];
        let _lead = crate::kit::lead_ranks(crate::kit::SHELF_LEAD);
        let mut missing = Vec::new();
        for selected in [None, Some(Item::Recent(0)), Some(Item::Game(0, 0)), Some(Item::System(0)), Some(Item::Favorites), Some(Item::SmartShelf(0)), Some(Item::JustPlay), Some(Item::Series(0))] {
            for home in [true, false] {
                for starred in [false, true] {
                    let all = hints(selected, home, starred, true, true);
                    let _order = crate::kit::start_yields(start_yields(selected, home));
                    let shown = crate::kit::top_hints(&all, crate::kit::MAX_HINTS);
                    for (key, label) in &all {
                        if !(shown.iter().any(|h| h.0 == *key) || OUT.iter().any(|(h, k, l, _)| *h == home && k == key && l == label)) {
                            missing.push(format!("{selected:?}, home {home}: {key} {label} is in no bar: {shown:?}"));
                        }
                    }
                    // A game's card (its box, the back of the box) and the search stay on every bar of four.
                    if all.iter().any(|h| h.0 == "X") {
                        assert!(shown.iter().any(|h| h.0 == "X"), "{selected:?}, home {home}: X stays: {shown:?}");
                    }
                    if matches!(selected, Some(Item::SmartShelf(_))) {
                        // Found in the 0.9 hint-bar check: the one way to change, order, rename or delete a smart shelf.
                        assert!(shown.contains(&("X", "Options")), "a smart shelf says Options: {shown:?}");
                    }
                    assert!(shown.contains(&("SELECT", "Search")), "{selected:?}, home {home}: {shown:?}");
                    assert!(shown.iter().any(|h| h.0 == "A"), "{shown:?}");
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    /// Without games there is nothing to search: SELECT opens Recent games as before, and the bar says so.
    #[test]
    fn select_says_search_only_where_there_is_something_to_find() {
        for selected in [None, Some(Item::Recent(0)), Some(Item::System(0)), Some(Item::Favorites), Some(Item::Game(0, 0))] {
            for home in [true, false] {
                let with = hints(selected, home, false, true, true);
                assert!(with.contains(&("SELECT", "Search")) && !with.contains(&("SELECT", "Recent games")), "{with:?}");
                let without = hints(selected, home, false, true, false);
                assert!(without.contains(&("SELECT", "Recent games")) && !without.iter().any(|h| h.1 == "Search"), "{without:?}");
            }
        }
    }

    #[test]
    fn the_hint_bar_offers_start_for_settings_everywhere() {
        for selected in [None, Some(Item::Recent(0)), Some(Item::System(0)), Some(Item::Favorites), Some(Item::Game(0, 0))] {
            for home in [true, false] {
                let hints = hints(selected, home, false, true, true);
                assert!(hints.contains(&("START", "Settings")), "{selected:?}, home {home}: {hints:?}");
                assert!(hints.contains(&("SELECT", "Search")), "SELECT stays: {hints:?}");
            }
        }
    }

    #[test]
    fn games_and_systems_with_a_console_page_offer_x_and_nothing_else_does() {
        for selected in [Some(Item::Recent(0)), Some(Item::Game(0, 0))] {
            for page in [false, true] {
                let h = hints(selected, true, false, page, true);
                assert_eq!(h.iter().filter(|h| **h == ("X", "Details")).count(), 1, "{selected:?}: {h:?}");
            }
        }
        assert!(hints(Some(Item::System(0)), true, false, true, true).contains(&("X", "Details")), "a system with a fact sheet");
        // The emulator choice was "extremely hidden": the bar shows X Details on a console, the way to its page
        // and its START Runs on; last in the list, it gave way to SELECT and START.
        let shown = crate::kit::top_hints(&hints(Some(Item::System(0)), true, false, true, true), crate::kit::MAX_HINTS);
        assert!(shown.contains(&("X", "Details")), "{shown:?}");
        assert!(!hints(Some(Item::System(0)), true, false, false, true).iter().any(|h| h.0 == "X"), "a system without one (Ports)");
        // A series said "A Play" and had no X; it opens (its games) and X shows its card.
        for page in [false, true] {
            // What the bar shows (four at most, `kit::top_hints`), not only what the list holds.
            let h = crate::kit::top_hints(&hints(Some(Item::Series(0)), true, false, page, true), crate::kit::MAX_HINTS);
            assert!(h.contains(&("A", "Open")) && h.contains(&("X", "Details")), "{h:?}");
        }
        for selected in [None, Some(Item::Favorites), Some(Item::Streaming)] {
            assert!(!hints(selected, true, false, true, true).iter().any(|h| h.0 == "X"), "{selected:?}");
        }
    }

    #[test]
    fn android_handheld_footer_labels_quick_settings_as_back_and_taps_open_quick_settings() {
        assert_eq!(quick_settings_key_in(true, false), "BACK", "Android handheld uses BACK");
        assert_eq!(quick_settings_key_in(true, true), "HOME", "Android TV keeps HOME");
        assert_eq!(quick_settings_key_in(false, false), "HOME", "Linux keeps HOME");

        let android_home = hints_with_quick_key(Some(Item::System(0)), true, false, true, true, quick_settings_key_in(true, false));
        assert!(android_home.contains(&("BACK", "Quick settings")), "{android_home:?}");
        assert!(!android_home.iter().any(|(k, _)| *k == "HOME"), "Android handheld footer must not promise HOME: {android_home:?}");
        assert_eq!(crate::touch_ui::hint_button("BACK"), Some(Button::Mode), "tapping BACK Quick settings opens Quick settings");

        let linux_home = hints_with_quick_key(Some(Item::System(0)), true, false, true, true, quick_settings_key_in(false, false));
        assert!(linux_home.contains(&("HOME", "Quick settings")), "{linux_home:?}");
    }

    #[test]
    fn start_alone_opens_settings_when_let_go() {
        let mut t = StartTap::default();
        t.pressed(Button::Start, false);
        assert!(!t.released(Button::Select), "another button letting go is not START");
        assert!(t.released(Button::Start));
        assert!(!t.released(Button::Start), "once");
    }

    #[test]
    fn start_with_select_or_another_button_is_a_combo_not_settings() {
        let mut t = StartTap::default();
        // SELECT first, then START: the exit combo.
        t.pressed(Button::Select, false);
        t.pressed(Button::Start, true);
        assert!(!t.released(Button::Start));
        // START first, then SELECT.
        t.pressed(Button::Start, false);
        t.pressed(Button::Select, true);
        assert!(!t.released(Button::Start));
        // START + Vol (brightness).
        t.pressed(Button::Start, false);
        t.disarm();
        assert!(!t.released(Button::Start));
    }

    #[test]
    fn order_console_games_keeps_default_order_and_lifts_favourites_stably_when_enabled() {
        let indices = vec![0, 1, 2, 3, 4];
        let is_fav = |g: usize| matches!(g, 2 | 4);
        assert_eq!(order_console_games(indices.clone(), false, is_fav), vec![0, 1, 2, 3, 4]);
        assert_eq!(order_console_games(indices.clone(), true, is_fav), vec![2, 4, 0, 1, 3]);
        assert_eq!(order_console_games(indices.clone(), true, |_| false), vec![0, 1, 2, 3, 4]);
        assert_eq!(order_console_games(indices, true, |_| true), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn a_bookend_stands_only_between_favourites_and_other_games() {
        let before = |on: bool, stars: &[bool]| bookend_before(on, stars.iter().copied());
        assert_eq!(before(true, &[true, true, false, false]), Some(2));
        assert_eq!(before(true, &[true, true]), None, "favourites alone");
        assert_eq!(before(true, &[false, false]), None, "no favourite");
        assert_eq!(before(true, &[]), None);
        assert_eq!(before(false, &[true, false]), None, "Favourites first is off: one group from A to Z");
    }
}
