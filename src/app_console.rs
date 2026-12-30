//! Part of the pocket-ui binary: the console pages (`pocket_ui::console_page`, X on a system) and the short facts
//! about a selected system on the shelf (`pocket_ui::consoles`). What the page says about this Pocket (games, time
//! played, the emulator, the BIOS) is gathered here from the library, the recent games and the launch routing, and
//! so are the links of Credits & links (`pocket_ui::credits_page`, X on the page): the related consoles and the
//! consoles with the same chip that are in the library, and the games of the library by the console's makers.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pocket_ui::console_credits;
use pocket_ui::console_page::{self, Look, Out, Page, PageData};
use pocket_ui::consoles::{self, Here};
use pocket_ui::credits_page::{CreditsData, Link, LinkRow, GAMES_MAX};
use pocket_ui::gfx::Canvas;
use pocket_ui::pad::Button;
use pocket_ui::palette::pal;
use pocket_ui::settings::Theme;
use pocket_ui::text::Face;

use super::{stripe, system_short, App, Item, Screen, host_bin};

/// The open console page and the system (index into the library) it is about.
pub(crate) struct OpenConsole {
    pub page: Page,
    pub system: usize,
    /// The pages a link of Credits & links was followed from, newest last: B goes back to them, and to the game's card that
    /// lay over one of them when its More › Console opened the next page.
    pub back: Vec<(Page, usize, Option<super::app_card::OpenCard>)>,
    /// The game's card the page was opened from (X More › Console): the last B puts it back.
    pub card: Option<super::app_card::OpenCard>,
}

/// How many console pages B can go back through.
const BACK_MAX: usize = 8;

/// `--snapshot` draws the pages as on the device, where pocket-core is installed.
pub(crate) static ASSUME_POCKET_CORE: AtomicBool = AtomicBool::new(false);

pub(crate) fn pocket_core_installed() -> bool {
    ASSUME_POCKET_CORE.load(Ordering::Relaxed) || Path::new(host_bin()).exists()
}

/// A console's headline in the interface's language, `w` wide on one line or two: broken between its facts ("Sony · 1994" /
/// "fifth generation"), as many of them on the first as fit, by words where a fact alone is too wide.
pub(crate) fn headline_lines(text: &mut pocket_ui::text::Text, headline: &str, w: i32) -> Vec<String> {
    let whole = text.translated(headline).to_string();
    text.literal(|text| {
        if text.width(Face::Body, 28, &whole) <= w {
            return vec![whole];
        }
        let broken = whole.rmatch_indices(" · ").map(|(at, sep)| (&whole[..at], &whole[at + sep.len()..]));
        let cut = broken.into_iter().find(|(first, last)| text.width(Face::Body, 28, first) <= w && text.width(Face::Body, 28, last) <= w);
        match cut {
            Some((first, last)) => vec![first.to_string(), last.to_string()],
            None => text.wrap_prose_at_most(Face::Body, 28, &whole, w, 2),
        }
    })
}

impl App {
    /// Whether X on this item opens a console page: a system the fact sheets know.
    pub(crate) fn has_console_page(&self, item: Option<Item>) -> bool {
        matches!(item, Some(Item::System(s)) if self.systems.get(s).is_some_and(|sys| consoles::for_system(&sys.name).is_some()))
    }

    /// X: the console page on a system, the game's card on a game.
    pub(crate) fn open_details(&mut self) {
        match self.items.get(self.sel).copied() {
            Some(Item::System(s)) => self.open_console(s),
            // By series: the series card in place of the console page (`app_series`).
            Some(Item::Series(i)) => self.open_series_card(i),
            _ => {
                let tip = self.shelf_tip();
                self.open_card();
                if tip == Some(pocket_ui::shelf::FirstGameTip::Details) && self.card.is_some() {
                    self.set_game_tip(Some(pocket_ui::shelf::FirstGameTip::Status));
                }
            }
        }
    }

    fn open_console(&mut self, s: usize) {
        if let Some(page) = self.console_page(s) {
            self.console = Some(OpenConsole { page, system: s, back: Vec::new(), card: None });
        }
    }

    /// X More › Console on a game's card: its console page over the card, which comes back with the page's last B. The way to
    /// a console (and its START Runs on) in the Cabinet, which has no console to select.
    pub(crate) fn open_console_from_card(&mut self) {
        let Some(system) = self.card.as_ref().map(|o| o.system.clone()) else { return };
        let Some(s) = self.systems.iter().position(|sys| pocket_ui::region_pairs::same_shelf(&sys.name, &system)) else {
            pocket_ui::ui_sound::refuse();
            return;
        };
        let Some(page) = self.console_page(s) else {
            pocket_ui::ui_sound::refuse();
            return;
        };
        let card = self.card.take();
        // A card followed from Credits & links lies over a console page: the new page goes onto that page's way back
        // (B returns to it, then to the card it was opened from), as a followed link does.
        if let Some(mut open) = self.console.take() {
            let from = std::mem::replace(&mut open.page, page);
            open.back.push((from, open.system, card));
            if open.back.len() > BACK_MAX {
                open.back.remove(0);
            }
            open.system = s;
            self.console = Some(open);
            return;
        }
        self.console = Some(OpenConsole { page, system: s, back: Vec::new(), card });
    }

    /// The console page of a system of the library, with what this Pocket knows about it.
    fn console_page(&self, s: usize) -> Option<Page> {
        let sys = self.systems.get(s)?;
        let console = consoles::for_system(&sys.name)?;
        let data = PageData {
            console,
            stripe: stripe(&sys.name),
            games: sys.games.len(),
            played_secs: self.system_played_secs(s),
            last: self.system_last_played(s).map(|(name, at, _)| (name, at)),
            runs_on: self.system_runs_on(s),
            bios: consoles::bios_status(&sys.name, &pocket_ui::hostsys::bios_dirs()),
            achievements: self.console_achievements(s),
            colour: (!pocket_ui::system_art::colours_of(&sys.name).is_empty()).then(|| pocket_ui::system_art::colour_name(&sys.name)),
        };
        Some(Page::new(data))
    }

    /// The library system that plays `target`'s games (a link's ROCKNIX id), as a link: its console page when it has
    /// one, else its games.
    fn link_to_system(&self, target: &str) -> Option<Link> {
        let s = self.systems.iter().position(|x| !x.games.is_empty() && console_credits::folder_plays(&x.name, target))?;
        Some(if consoles::for_system(&self.systems[s].name).is_some() { Link::Console(s) } else { Link::Games(s) })
    }

    /// Credits & links of a system: the file's credits with the links found in the library.
    fn credits_data(&self, s: usize) -> Option<CreditsData> {
        let started = Instant::now();
        let name = self.systems.get(s)?.name.clone();
        let credits = console_credits::for_system(&name)?;
        let console = consoles::for_system(&name)?;
        let same_chip: Vec<LinkRow> = credits
            .same_chips()
            .into_iter()
            .filter_map(|(other, chips)| {
                let link = self.link_to_system(other)?;
                let names: Vec<&str> = chips.iter().map(|&i| credits.chips[i].name.as_str()).collect();
                Some(LinkRow {
                    name: consoles::for_system(other).map_or(other, consoles::shown_name).to_string(),
                    note: names.join(" · "),
                    stripe: stripe(other),
                    link,
                })
            })
            .collect();
        let mut family_links = Vec::new();
        let mut rest = Vec::new();
        for r in &credits.family {
            match r.system.as_deref().and_then(|t| self.link_to_system(t).map(|l| (t, l))) {
                Some((target, link)) => family_links.push(LinkRow {
                    name: r.name.clone(),
                    note: r.relation.word().to_string(),
                    stripe: stripe(target),
                    link,
                }),
                None => rest.push((r.relation, r.name.clone())),
            }
        }
        let by_makers = self.games_by_makers(&credits.game_makers);
        let games_ready = by_makers.is_some();
        let (games, games_more) = by_makers.unwrap_or_default();
        println!(
            "credits {name}: {} links, {} games by the makers{} in {:?}",
            same_chip.len() + family_links.len(),
            games.len() + games_more,
            if games_ready { "" } else { " (catalog not ready)" },
            started.elapsed()
        );
        Some(CreditsData {
            credits,
            console_name: consoles::shown_name(console).to_string(),
            stripe: stripe(&name),
            same_chip,
            family_links,
            family_text: CreditsData::group_text(&rest),
            games,
            games_more,
            games_ready,
        })
    }

    /// Games of the library whose developer is one of `makers` (gamedb's names), oldest first, one per game: the first
    /// `GAMES_MAX` as links, and how many more there are. From Curator's catalog, which is built in the background
    /// after the first frame: None until it is there (the page says it is getting ready and `credits_refresh` fills
    /// it in), so opening the page never looks up a game's facts on this thread.
    fn games_by_makers(&self, makers: &[String]) -> Option<(Vec<LinkRow>, usize)> {
        if makers.is_empty() {
            return Some((Vec::new(), 0));
        }
        let ix = self.curator.index.as_ref()?;
        // The catalog's games by the makers, with the catalog's indices, which are the library's when it was built: a
        // game that moved since is left out.
        let mut found: Vec<&pocket_ui::curator::Features> = ix
            .catalog
            .games
            .iter()
            .filter(|f| {
                let (si, gi) = f.at;
                self.systems.get(si).and_then(|s| s.games.get(gi)).is_some_and(|g| g.path == f.path) && f.developers.iter().any(|d| makers.contains(d))
            })
            .collect();
        found.sort_by_cached_key(|f| (f.year, f.name.to_lowercase()));
        // A game kept as two files, or on two systems, is listed once.
        let mut seen = std::collections::HashSet::new();
        found.retain(|f| f.qid.as_deref().is_none_or(|q| seen.insert(q)));
        let more = found.len().saturating_sub(GAMES_MAX);
        let rows = found
            .into_iter()
            .take(GAMES_MAX)
            .map(|f| {
                let (year, name, (si, gi)) = (f.year, f.name.as_str(), f.at);
                let system = &self.systems[si].name;
                let short = system_short(&self.systems, system);
                LinkRow {
                    name: name.to_string(),
                    note: year.map_or(short.clone(), |y| format!("{short} · {y}")),
                    stripe: stripe(system),
                    link: Link::Game(si, gi),
                }
            })
            .collect();
        Some((rows, more))
    }

    /// Curator's catalog was (re)built: an open Credits & links that waited for it gets its games.
    pub(crate) fn credits_refresh(&mut self) {
        let Some(open) = self.console.as_ref() else { return };
        let Some(credits) = open.page.credits.as_ref() else { return };
        let makers = &credits.data.credits.game_makers;
        if let Some((games, more)) = self.games_by_makers(makers) {
            if let Some(c) = self.console.as_mut().and_then(|o| o.page.credits.as_mut()) {
                c.set_games(games, more);
            }
        }
    }

    /// X on a console page: Credits & links.
    fn open_credits(&mut self) {
        let Some(s) = self.console.as_ref().map(|o| o.system) else { return };
        if let Some(data) = self.credits_data(s) {
            if let Some(open) = self.console.as_mut() {
                open.page.open_credits(data);
            }
        }
    }

    /// A on a link of Credits & links.
    fn follow_link(&mut self, link: Link) {
        match link {
            Link::Console(s) => {
                let Some(page) = self.console_page(s) else { return };
                let Some(mut open) = self.console.take() else { return };
                let from = std::mem::replace(&mut open.page, page);
                open.back.push((from, open.system, None));
                if open.back.len() > BACK_MAX {
                    open.back.remove(0);
                }
                open.system = s;
                self.console = Some(open);
            }
            Link::Games(s) => self.open_games(s),
            Link::Game(s, g) => {
                let Some(sys) = self.systems.get(s) else { return };
                let Some(game) = sys.games.get(g) else { return };
                let (system, name, path) = (sys.name.clone(), game.name.clone(), game.path.clone());
                // The card lies over the console page; B on it comes back here.
                self.show_card(Item::Game(s, g), system, name, path);
            }
        }
    }

    /// A system's list of games, as A on its row; the console pages close.
    fn open_games(&mut self, s: usize) {
        self.console = None;
        self.home_item = Some(Item::System(s));
        self.screen = Screen::Games(s);
        self.sel = 0;
        self.rebuild();
    }

    /// The game of the system played last, when, and its file; only games still in the library.
    fn system_last_played(&self, s: usize) -> Option<(String, u64, PathBuf)> {
        let sys = self.systems.get(s)?;
        self.recents
            .list
            .iter()
            .find(|r| r.system == sys.name && sys.games.iter().any(|g| g.path == r.path))
            .map(|r| (r.name.clone(), r.last_played, r.path.clone()))
    }

    /// Seconds played on the system: per game the larger of the library's count and the recent games' (which
    /// also has time from before sessions were counted, but only for the last 20 games).
    fn system_played_secs(&self, s: usize) -> u64 {
        let Some(sys) = self.systems.get(s) else { return 0 };
        sys.games
            .iter()
            .map(|g| {
                let recent = self.recents.list.iter().find(|r| r.path == g.path).map_or(0, |r| r.play_secs);
                self.library.get(&g.path).secs.max(recent)
            })
            .sum()
    }

    /// What plays the system here, as `launch` would start one of its games.
    pub(crate) fn system_runs_on(&self, s: usize) -> Option<String> {
        let sys = self.systems.get(s)?;
        // Android: no app for a system only an app plays ("Cemu (not installed)"), as its Get row and the start say.
        if let Some(missing) = consoles::app_not_installed(&sys.name) {
            return Some(missing);
        }
        let (emulator, core) = self.route(sys, None, pocket_core_installed());
        // The default remains selected while the bundle is missing. This line describes
        // what is available on this device. Runs on and the launch notice explain the choice.
        if emulator == "hakux" && !(pocket_ui::hakux::supported(pocket_ui::device::current()) && pocket_ui::hakux::installed()) {
            return None;
        }
        consoles::runner_text(&emulator, &core)
    }

    pub(crate) fn console_input(&mut self, b: Button) {
        let Some(open) = self.console.as_mut() else { return };
        match open.page.press(b) {
            Out::None => {}
            // Back to the console a link was followed from (its Credits & links as they were), or to Home.
            Out::Back => match open.back.pop() {
                Some((page, system, card)) => {
                    open.page = page;
                    open.system = system;
                    // The card whose More › Console opened the page B left: over the page it came from again.
                    if card.is_some() {
                        self.card = card;
                    }
                }
                // Opened from a game's card: back to it.
                None => {
                    let card = open.card.take();
                    self.console = None;
                    if card.is_some() {
                        self.card = card;
                    }
                }
            },
            Out::Emulator => {
                let s = open.system;
                self.emu_choice_for_console(s);
            }
            // As A on the system's row.
            Out::Games => {
                let s = open.system;
                self.open_games(s);
            }
            Out::Credits => self.open_credits(),
            Out::Open(link) => self.follow_link(link),
            // The console in its next colour, everywhere at once: the shelf card, this page, the start and the way out.
            Out::Colour(step) => {
                let s = open.system;
                if let Some(name) = self.systems.get(s).map(|sys| sys.name.clone()) {
                    if pocket_ui::system_art::step_colour(&name, step) {
                        if let Some(open) = self.console.as_mut() {
                            open.page.data.colour = Some(pocket_ui::system_art::colour_name(&name));
                        }
                        self.console_look_changed();
                        self.save_settings();
                    }
                }
            }
        }
    }

    pub(crate) fn paint_console(&mut self, c: &mut Canvas) {
        let Some(s) = self.console.as_ref().map(|o| o.system) else { return };
        let (bw, bh) = console_page::art_box();
        let art = self.system_art(Item::System(s), bw, bh);
        let corner = self.status_corner();
        let look = if self.theme == Theme::Split { Look::split() } else { Look::plain() };
        let Some(open) = self.console.as_mut() else { return };
        let hits = open.page.paint(c, &mut self.text, art.as_deref(), Some(&corner), look);
        for (area, b) in hits.buttons {
            self.hits.button(area, b);
        }
        // Credits & links: a tap on a link selects it, a second tap opens it.
        for (area, row) in hits.rows {
            self.hits.row(area, row);
        }
        // A swipe scrolls the page as up and down do.
        if let Some((row, rows, pitch)) = hits.scroll {
            self.hits.list(row, rows, 0.0, pitch);
        }
    }

    /// The Split look's room under a selected system's name: the fact sheet's headline at `y`, then the short facts
    /// down to `bottom`. A system without a fact sheet gets its own rows (Your games, Runs on) at `y`, so the room is
    /// never empty. False (nothing drawn) for anything that is not a system.
    pub(crate) fn paint_system_facts(&mut self, c: &mut Canvas, item: Item, x: i32, y: i32, w: i32, bottom: i32) -> bool {
        let Item::System(s) = item else { return false };
        let Some(sys) = self.systems.get(s) else { return false };
        let console = consoles::for_system(&sys.name);
        let here = Here {
            games: sys.games.len(),
            last: self.system_last_played(s).map(|(name, _, _)| name),
            runs_on: self.system_runs_on(s),
        };
        let rows = match console {
            Some(console) => consoles::shelf_rows(console, &here),
            None => consoles::here_rows(&here),
        };
        // On two lines where a narrow column can't hold it on one ("Sony · 1994 · fifth generation" at Large lost its end over
        // a third of the page left empty), unless the extra line would push the Ended fact off the Brick's tight column.
        let mut y = y;
        if let Some(h) = console.and_then(|c| c.lines.headline.as_ref()) {
            let lines = headline_lines(&mut self.text, h, w);
            let extra = if lines.len() > 1 { pocket_ui::type_scale::line(28, 8) } else { 0 };
            let keeps_ended = |first: i32| console_page::facts_shown(c, &rows, first, bottom).iter().any(|r| r.label == "Ended");
            if lines.len() > 1 && keeps_ended(y + 60) && !keeps_ended(y + extra + 60) {
                let whole = self.text.translated(h).to_string();
                self.text.literal(|text| {
                    let (px, s) = text.fit_sizes(Face::Body, &[24, 21], &whole, w);
                    text.draw(c, Face::Body, px, x, y, pal().split_dim, &s);
                });
            } else {
                self.text.literal(|text| {
                    for (i, l) in lines.iter().enumerate() {
                        y += if i > 0 { extra } else { 0 };
                        text.draw(c, Face::Body, 28, x, y, pal().split_dim, l);
                    }
                });
            }
        }
        let top = if console.is_some() { y + 60 } else { y + 20 };
        console_page::paint_facts(c, &mut self.text, &rows, x, top, w, bottom, pal().dust, pal().chalk);
        true
    }

    /// `--snapshot console:<system>[:sources|:credits][:keys=<l|r>...][:<n>]`: the system's console page, its sources with `sources`,
    /// Credits & links with `credits`, `keys=rr` Left/Right pressed on it (the colour).
    pub(crate) fn console_snapshot(&mut self, rest: &str) {
        ASSUME_POCKET_CORE.store(true, Ordering::Relaxed);
        let id = rest.split(':').next().unwrap_or_default();
        let Some(s) = self.systems.iter().position(|sys| pocket_ui::region_pairs::same_shelf(&sys.name, &id)) else {
            eprintln!("console:{id}: no such system in the library");
            return;
        };
        self.screen = Screen::Home;
        self.rebuild();
        self.open_console(s);
        if rest.split(':').any(|p| p == "sources") {
            if let Some(open) = self.console.as_mut() {
                open.page.press(Button::West);
            }
        }
        // `keys=lr`: Left (l) and Right (r) pressed on the page, through the same handler as a pad's.
        for key in rest.split(':').find_map(|p| p.strip_prefix("keys=")).unwrap_or_default().chars() {
            self.console_input(if key == 'l' { Button::Left } else { Button::Right });
        }
        if rest.split(':').any(|p| p == "credits") {
            // As on the device a moment after the start: Curator's catalog is there.
            self.curator_build(true, true);
            self.open_credits();
        }
    }

    /// After the first paint (which measures the page): `<n>` presses of Down.
    pub(crate) fn console_snapshot_scroll(&mut self, rest: &str) {
        let downs: usize = rest.split(':').skip(1).find_map(|p| p.parse().ok()).unwrap_or(0);
        if let Some(open) = self.console.as_mut() {
            for _ in 0..downs {
                open.page.press(Button::Down);
            }
        }
    }

    /// `--snapshot shelf:<system>[:<look>]`: Home in that look (shelf, split, cabinet; Split by
    /// default) with the system selected and pulled out.
    pub(crate) fn shelf_snapshot(&mut self, rest: &str) {
        ASSUME_POCKET_CORE.store(true, Ordering::Relaxed);
        let mut parts = rest.split(':');
        let id = parts.next().unwrap_or_default();
        self.theme = match parts.next().unwrap_or("split") {
            "shelf" => Theme::Shelf,
            "cabinet" => Theme::Cabinet,
            "easy" => Theme::Big,
            _ => Theme::Split,
        };
        self.screen = Screen::Home;
        self.rebuild();
        // Box art is read at once, not on the thread (the games' cases, `app_cabinet`).
        self.cabinet.inline = true;
        // `favorites[:shelf:games:<row>]`: the Favourites row (a mixed one), that row selected.
        if id == "favorites" {
            self.screen = Screen::Favorites;
            self.rebuild();
            self.sel = rest.split(':').nth(3).and_then(|r| r.parse().ok()).unwrap_or(0).min(self.items.len().saturating_sub(1));
            self.prev_sel = self.sel;
        }
        if let Some(s) = self.systems.iter().position(|sys| pocket_ui::region_pairs::same_shelf(&sys.name, &id)) {
            if let Some(i) = self.items.iter().position(|it| *it == Item::System(s)) {
                self.sel = i;
                self.prev_sel = i;
            }
            // `:games[:<row>]`: the system's list of games, that row selected.
            if parts.next() == Some("games") {
                self.screen = Screen::Games(s);
                self.rebuild();
                self.sel = parts.next().and_then(|r| r.parse().ok()).unwrap_or(0).min(self.items.len().saturating_sub(1));
                self.prev_sel = self.sel;
            }
        }
        // `:menu` keeps the translated menu cases in view, also in Cabinet (the default may select Favourites' games).
        if rest.split(':').nth(2) == Some("menu") {
            self.sel = self.items.iter().position(|i| *i == Item::Search).unwrap_or(0);
            self.prev_sel = self.sel;
        }
        self.moved_at = Instant::now() - Duration::from_secs(2);
    }

    /// `--snapshot bench-shelf[:<look>]`: what a move on Home costs (docs/LATENCY.md "A move on Home"). Home in that
    /// look (Split by default) with Curator's index there, as a moment after the start; then Down to the end of the
    /// list and Up to its top, and for each move the first frame `draw` makes after it, in thread CPU time (a frame
    /// preempted by a compile is not a slow one), with the letters it drew on the spot and the strings it ran through
    /// the German patterns. The speed guard's `nav` is this frame on the device (tests/shelf_moves.rs). On a small panel
    /// the measured frame includes the reduction to the panel (`scaled_layout::ScaledFrame::render`).
    /// An optional `:<system>` after the look uses that system's games, capped at 120 moves each way;
    /// Cabinet then moves between books with Right/Left rather than between shelves with Down/Up.
    /// A final `:settled` paints 100 ms after each press, including Easy’s newly visible neighbour fronts.
    pub(crate) fn bench_shelf(&mut self, look: &str, w: u32, h: u32) -> ShelfBench {
        let mut parts = look.split(':');
        let look = parts.next().unwrap_or("split");
        let system = parts.next();
        let moment = if parts.next() == Some("settled") { Duration::from_millis(100) } else { pocket_ui::frame_clock::frames(1) };
        self.shelf_snapshot(&format!(":{look}"));
        if look == "big" {
            self.theme = Theme::Big;
            self.rebuild();
        }
        if let Some(s) = system.filter(|_| look != "big").and_then(|id| self.systems.iter().position(|s| pocket_ui::region_pairs::same_shelf(&s.name, &id))) {
            self.screen = Screen::Games(s);
            self.rebuild();
        }
        // Box art the way the app reads it, on the thread (a snapshot reads it at once).
        self.cabinet.inline = false;
        self.pictures.sync = true;
        self.curator_build(true, true);
        self.rebuild();
        self.sel = Item::first_row(&self.items);
        self.prev_sel = self.sel;
        pocket_ui::status_corner::start(|| {});
        self.text.prewarm();
        self.text.finish_prewarm();
        let cpu = || pocket_ui::run_ahead::thread_cpu_ms() * 1000.0;
        // A small panel's frame as on the device: the design canvas and the live reduction, or painted natively
        // (`POCKETUI_PAINT`, `scaled_layout::ScaledFrame::render`). A panel of the canvas's own size is painted as is.
        // `POCKETUI_SNAPSHOT_NATIVE`'s probe (the page laid out at the panel's own size) is painted as it is.
        let panel = crate::snapshot_panel_dims();
        let direct = pocket_ui::scaled_layout::logical_size(panel) != (w, h);
        let mut scaler = pocket_ui::scaled_layout::ScaledFrame::default();
        let mut screen = vec![0u32; if direct { (w * h) as usize } else { panel.0 as usize * panel.1 as usize }];
        let mut frame = |app: &mut App| app.device_frame(&mut scaler, &mut screen, panel, direct.then_some((w, h)));
        // Once over the whole list first: every picture is in the cache, as after the first few moves on the device
        // (snapshots decode on the spot; on the device the loader's thread has long been done).
        let last = self.items.len().saturating_sub(1).min(if system.is_some() { 120 } else { usize::MAX });
        let (next, previous) = if look == "big" || (system.is_some() && look == "cabinet") { (Button::Right, Button::Left) } else { (Button::Down, Button::Up) };
        let moves: Vec<Button> = std::iter::repeat_n(next, last).chain(std::iter::repeat_n(previous, last)).collect();
        // Every machine sees the same first refresh, not a smaller turn just because the last frame was faster.
        // Browse continuously, one move per refresh (or per settled sample).
        pocket_ui::frame_clock::hold();
        let step = |app: &mut App, b| {
            app.step(b);
            app.moved_at = pocket_ui::frame_clock::now();
            pocket_ui::frame_clock::step(moment);
        };
        for _ in 0..2 {
            for b in &moves {
                step(self, *b);
                frame(self);
            }
        }
        let mut us = Vec::new();
        let mut changes = 0;
        let (glyphs, patterns, passes) = (self.text.drawn_on_the_spot(), self.text.pattern_runs(), pocket_ui::gfx::design_passes());
        let shadows = pocket_ui::cabinet_art::SHADOWS_MADE.load(std::sync::atomic::Ordering::Relaxed);
        let mut worst = (0.0, String::new());
        for b in &moves {
            let previous = self.sel;
            step(self, *b);
            changes += usize::from(self.sel != previous);
            let t = cpu();
            frame(self);
            let took = cpu() - t;
            if took > worst.0 {
                worst = (took, format!("{:?}", self.items.get(self.sel)));
            }
            us.push(took);
        }
        pocket_ui::frame_clock::thaw();
        us.sort_by(f64::total_cmp);
        let at = |q: f64| us.get(((us.len() as f64 - 1.0) * q).round() as usize).copied().unwrap_or(0.0);
        ShelfBench {
            moves: us.len(),
            changes,
            moment_ms: moment.as_secs_f64() * 1000.0,
            p50_us: at(0.5),
            p95_us: at(0.95),
            max_us: at(1.0),
            glyphs: self.text.drawn_on_the_spot() - glyphs,
            patterns: self.text.pattern_runs() - patterns,
            worst: worst.1,
            design_passes: (pocket_ui::gfx::design_passes() - passes) as f64 / us.len().max(1) as f64,
            shadows_made: pocket_ui::cabinet_art::SHADOWS_MADE.load(std::sync::atomic::Ordering::Relaxed) - shadows,
        }
    }
}

impl App {
    /// One frame as `draw` paints it on the device, for the benches: the page, what goes over it and the reduction
    /// to `panel` (`ScaledFrame::render`, native or scaled as POCKETUI_PAINT says) into `screen`; with `design` the
    /// design canvas of that size as it is (`POCKETUI_SNAPSHOT_NATIVE`'s probe, a panel of the canvas's own size).
    pub(crate) fn device_frame(&mut self, scaler: &mut pocket_ui::scaled_layout::ScaledFrame, screen: &mut [u32], panel: (u32, u32), design: Option<(u32, u32)>) {
        self.motion_frame_begin(pocket_ui::frame_clock::now());
        let mut paint = |c: &mut Canvas| {
            self.paint_in_appearance(c, &mut |app, c| {
                app.paint(c);
                app.motion_after_paint(c);
                app.sys.paint(c, &mut app.text, app.menu.is_none());
                app.paint_leave(c);
            })
        };
        match design {
            Some((w, h)) => paint(&mut Canvas::new(screen, w, h)),
            None => scaler.render(screen, panel, &mut paint),
        }
    }
}

/// What `App::bench_shelf` measured: the first frame after a move on Home, over all moves.
pub(crate) struct ShelfBench {
    pub moves: usize,
    pub changes: usize,
    pub moment_ms: f64,
    pub p50_us: f64,
    pub p95_us: f64,
    pub max_us: f64,
    pub glyphs: usize,
    pub patterns: usize,
    pub worst: String,
    /// Painted natively: how often a frame still went through `Canvas::design` (code not native yet), per move.
    pub design_passes: f64,
    /// Shape shadows (`cabinet_art::ShapeShadow`) made in the measured moves, after the list was browsed twice: 0 when
    /// every console's and handheld's shadow was kept.
    pub shadows_made: usize,
}
