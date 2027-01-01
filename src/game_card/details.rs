//! Game details. A section owns its actions, including those supplied by the library.
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Section { Play, Saves, Info, Media, Extras }

use Section::*;

const GRID: [Section; 5] = [Play, Saves, Info, Media, Extras];

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Play => "Play & options",
            Saves => "Saves",
            Info => "Info",
            Media => "Manual & media",
            Extras => "Cozy extras",
        }
    }

    /// The one line under the section's name on its page.
    pub fn subtitle(self) -> &'static str {
        match self {
            Play => "Start the game and choose how it runs.",
            Saves => "Your progress, your save states and their backups.",
            Info => "What the game is and how far you are.",
            Media => "The manual, the 3D box and the pictures.",
            Extras => "Your own touches, and tidying up.",
        }
    }

    /// The section after this one (`forward`) or before it, as L1 and R1 step through the pages, round at the ends.
    pub fn beside(self, forward: bool) -> Self {
        let at = GRID.iter().position(|s| *s == self).unwrap_or(0);
        GRID[(at + if forward { 1 } else { GRID.len() - 1 }) % GRID.len()]
    }

    fn of(kind: RowKind) -> Self {
        use RowKind::*;
        match kind {
            SaveVersions | RommSyncSaves | OlderSaves => Saves,
            GameOptions | Versions | AppSetup(_) | RommDownload => Play,
            Achievements => Info,
            Manual | Screenshots | Artwork | MatchGame | RefreshArtwork | ChooseCover | ResetCover => Media,
            Echoes | Stickers | Crate | Delete | Hide => Extras,
        }
    }

    fn actions(self, d: &CardData) -> Vec<Action> {
        use Action::*;
        let mut actions = match self {
            Play => vec![Launch],
            Saves => vec![Slots],
            Info => vec![Description, Facts, Rating],
            Media => vec![],
            Extras => vec![Note, Favourite],
        };
        for row in d.rows.iter().filter(|r| Self::of(r.kind) == self) {
            if row.kind == RowKind::GameOptions {
                actions.push(Runner);
            }
            actions.push(Row(row.kind));
            if row.kind == RowKind::GameOptions && d.game_profile.is_some() {
                actions.push(Profile);
            }
        }
        if self == Play {
            if d.game_profile.is_some() && !actions.contains(&Profile) {
                actions.push(Profile);
            }
            if d.port.is_some() { actions.push(Performance); }
            if d.console_page { actions.push(Console); }
        }
        if self == Media {
            actions.push(Inspect);
        }
        // "Pick several games" after the game's own touches, before the tidying rows (Into the crate, Delete, Hide),
        // which stay the page's last ones.
        if self == Extras && d.pick_several {
            let at = actions.iter().position(|a| matches!(a, Row(RowKind::Crate | RowKind::Delete | RowKind::Hide))).unwrap_or(actions.len());
            actions.insert(at, PickSeveral);
        }
        actions
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Launch, Runner, Profile, Performance, Console, Slots, Description, Facts, Rating, Note, Favourite, PickSeveral, Inspect, Row(RowKind),
}

impl Action {
    pub(super) fn label(self, d: &CardData) -> &str {
        match self {
            Self::Launch if d.continue_at.is_some() && !d.hardcore => "Resume",
            Self::Launch => "Play",
            Self::Runner => "Runs on",
            Self::Profile => "Tuned for this game",
            Self::Performance => "Performance",
            Self::Console => "Console page",
            Self::Slots => "Save states",
            Self::Description => "Overview",
            Self::Facts => "Full details",
            Self::Rating => "Status and rating",
            Self::Note => "Note",
            Self::Favourite if d.favorite => "Remove from Favourites",
            Self::Favourite => "Add to Favourites",
            Self::PickSeveral => "Pick several games",
            Self::Inspect => "3D Box",
            Self::Row(kind) => d.rows.iter().find(|r| r.kind == kind).map_or("", |r| r.title.as_str()),
        }
    }

    /// The line under the action's name on its section page: what it does, or what it holds now.
    pub(super) fn page_line(self, d: &CardData) -> Option<Say> {
        let words = |s: &str| Some(Say::Words(s.to_string()));
        match self {
            Self::Launch if d.hardcore => words(crate::achievements::hardcore::CARD_LINE),
            Self::Launch if d.continue_at.is_some() => words("Continue right where you stopped."),
            Self::Launch => words("Start the game."),
            Self::Runner => words("The emulator this game starts in."),
            Self::Profile => d.game_profile.as_ref().map(|h| Say::Words(h.summary.clone())),
            Self::Performance => d.port.as_ref().map(|(line, _)| Say::Words(line.clone())),
            Self::Console => words("The console's page and its emulators."),
            Self::Slots => words("Pick up from one of your saved moments."),
            Self::Description => words("Story, facts and game connections."),
            Self::Facts => words("Developer, publisher, play time and more."),
            Self::Rating => words("How far you are and how much you like it."),
            Self::Note => match d.note.lines().map(str::trim).find(|l| !l.is_empty()) {
                Some(first) => Some(Say::Name(first.to_string())),
                None => words("No note yet. Press A to write one."),
            },
            Self::Favourite => words("Keep it close at hand in your Favourites."),
            Self::PickSeveral => words("Mark more games on the shelf, then change them all at once."),
            Self::Inspect => words("Turn the whole case round and look at every side."),
            // Game options' own line names its emulator, which "Runs on" shows beside it.
            Self::Row(RowKind::GameOptions) => words("Picture, controls and speed for this game."),
            Self::Row(kind) => match d.rows.iter().find(|r| r.kind == kind) {
                Some(r) if !r.line.is_empty() => Some(Say::Words(r.line.clone())),
                _ if kind == RowKind::Artwork => words("Cover, game match and fresh pictures."),
                _ => None,
            },
        }
    }

    /// The value at the right of the action's row on its section page, where it has one.
    pub(super) fn page_value(self, d: &CardData) -> Option<Say> {
        match self {
            Self::Launch => d.played.map(|(_, secs)| Say::Words(crate::recents::duration(secs))),
            Self::Runner => d.rows.iter().find(|r| r.kind == RowKind::GameOptions).filter(|r| !r.line.is_empty()).map(|r| Say::Words(r.line.clone())),
            Self::Profile => d.game_profile.as_ref().filter(|h| h.customised).map(|_| Say::Words("Your settings win".into())),
            Self::Slots => Some(Say::Words(d.saves.as_ref().map_or_else(|| "None".to_string(), |s| s.summary().0))),
            Self::Facts => d.year.map(|y| Say::Name(y.to_string())),
            Self::Rating if !d.plain => Some(Say::Words(d.status.label().to_string())),
            _ => None,
        }
    }
}

/// A line on a section page: words the table translates, or a name (a note, a year) painted as it is.
#[derive(Clone, Debug, PartialEq)]
pub enum Say {
    Words(String),
    Name(String),
}

impl Say {
    fn name(&self) -> bool {
        matches!(self, Say::Name(_))
    }

    fn text(&self) -> &str {
        match self {
            Say::Words(s) | Say::Name(s) => s,
        }
    }

    fn fit(&self, text: &mut Text, px: u32, room: i32) -> String {
        if self.name() { text.fit_name(Face::Body, px, self.text(), room) } else { text.fit(Face::Body, px, self.text(), room) }
    }

    fn wrap(&self, text: &mut Text, px: u32, room: i32) -> Vec<String> {
        if self.name() { text.wrap_name(Face::Body, px, self.text(), room) } else { text.wrap_prose(Face::Body, px, self.text(), room) }
    }

    /// The width of `shown` (a piece fitted or wrapped from this line).
    fn width(&self, text: &mut Text, px: u32, shown: &str) -> i32 {
        if self.name() { text.literal(|t| t.width(Face::Body, px, shown)) } else { text.width(Face::Body, px, shown) }
    }

    fn draw(&self, c: &mut Canvas, text: &mut Text, px: u32, (x, base): (i32, i32), color: u32, shown: &str) -> i32 {
        if self.name() { text.draw_name(c, Face::Body, px, x, base, color, shown) } else { text.draw(c, Face::Body, px, x, base, color, shown) }
    }
}

/// The type sizes of a page row's name, largest first.
const PAGE_TITLE: [u32; 4] = [37, 32, 28, 24];
/// The value at the right of a row.
const PAGE_VALUE: u32 = 28;
/// The space round a row's words, and between the rows.
const PAGE_PAD: i32 = 14;
const PAGE_GAP: i32 = 8;

/// One row of a section page, measured: its name, value and up to two lines under the name, and its height.
struct PageRow {
    title: (u32, String),
    value: Option<(Say, String)>,
    line: Option<(Say, u32, Vec<String>)>,
    h: i32,
}

/// Measures `action`'s row `w` wide: the value takes what the name leaves (two fifths at least), the name the rest;
/// the line under it wraps over two lines at most, a size smaller before it is cut.
fn lay_row(text: &mut Text, d: &CardData, action: Action, w: i32) -> PageRow {
    let inner = w - STRIPE - 56;
    let name_w = text.width(Face::Title, PAGE_TITLE[0], action.label(d));
    let value = action.page_value(d).map(|v| {
        let shown = v.fit(text, PAGE_VALUE, (inner - name_w - 28).max(inner * 2 / 5));
        (v, shown)
    });
    let value_w = value.as_ref().map_or(0, |(v, shown)| v.width(text, PAGE_VALUE, shown) + 28);
    let title = text.fit_sizes(Face::Title, &PAGE_TITLE, action.label(d), inner - value_w);
    let line = action.page_line(d).map(|say| {
        let mut px = 26;
        let mut lines = say.wrap(text, px, inner);
        if lines.len() > 2 {
            px = 24;
            lines = say.wrap(text, px, inner);
        }
        if lines.len() > 2 {
            let rest = lines[1..].join(" ");
            lines.truncate(1);
            lines.push(if say.name() { text.fit_name(Face::Body, px, &rest, inner) } else { text.fit(Face::Body, px, &rest, inner) });
        }
        (say, px, lines)
    });
    let tp = type_scale::px(title.0) as i32;
    let h = match &line {
        Some((_, px, lines)) if !lines.is_empty() => 2 * PAGE_PAD + tp + 6 + lines.len() as i32 * type_scale::line(*px, 6),
        _ => type_scale::row(76, 37),
    };
    PageRow { title, value, line, h }
}

pub(super) struct Overview {
    pub(super) selected: Section,
    pub(super) short_system: Option<String>,
    // Preserve the column through the full-width last card.
    right: bool,
    opened: Instant,
    pub(super) report: bool,
    return_section: Option<(Section, usize)>,
    areas: Vec<(Section, Area)>,
}

impl Overview {
    fn step(&mut self, b: Button) {
        let row = match self.selected { Play | Saves => 0, Info | Media => 1, Extras => 2 };
        let row = match b {
            Button::Up => (row + 2) % 3,
            Button::Down => (row + 1) % 3,
            Button::Left | Button::Right if row == 2 => {
                self.right = b == Button::Right;
                0
            }
            _ => {
                self.right = !self.right;
                row
            }
        };
        self.selected = GRID[(row * 2 + self.right as usize).min(4)];
    }

    fn progress(&self, now: Instant) -> f32 {
        let span = crate::motion::span(crate::motion::Kind::Move, Duration::from_millis(280));
        if span.is_zero() { return 1.0; }
        (now.saturating_duration_since(self.opened).as_secs_f32() / span.as_secs_f32()).min(1.0)
    }
}

impl Card {
    pub fn show_details(&mut self) {
        self.info = None;
        self.info_look = false;
        self.boxed = None;
        self.box_from_shelf = false;
        self.focus = None;
        self.overview = Some(Overview {
            selected: Play, short_system: None, right: false, opened: crate::frame_clock::now(), report: false, return_section: None, areas: Vec::new(),
        });
    }

    /// The game's rotatable 3D box straight from the shelf (X held, R3; `box_key`), its details behind it for SELECT;
    /// B goes back to the shelf. False when the game has no box (`plain`): the details stay in front.
    pub fn show_box(&mut self) -> bool {
        if self.overview.is_none() {
            self.show_details();
        }
        if self.data.plain {
            return false;
        }
        self.open_inspect(InspectOrigin::Shelf);
        true
    }

    /// Opens the flat 2D `game_box::BoxView` directly for snapshot harness states (`--snapshot box:…`).
    pub fn open_legacy_box(&mut self) -> bool {
        if self.overview.is_none() {
            self.show_details();
        }
        if self.data.plain {
            return false;
        }
        self.mode = Mode::View;
        self.boxed = Some(crate::game_box::BoxView::new());
        self.box_from_shelf = false;
        self.focus = None;
        true
    }

    pub fn short_system(&mut self, name: String) {
        if let Some(v) = self.overview.as_mut() { v.short_system = Some(name); }
    }

    /// The full library record under Info.
    pub fn show_record(&mut self) {
        if let Some(v) = self.overview.as_mut() {
            v.selected = Info;
            v.report = true;
        }
    }

    pub fn on_grid(&self) -> bool {
        self.boxed.is_none() && self.info.is_none() && self.inspect().is_none() && self.overview.as_ref().is_some_and(|v| !v.report)
    }

    pub fn animating(&self, now: Instant) -> bool {
        self.boxed.as_ref().is_some_and(|b| b.animating(now))
            || self.on_grid() && self.overview.as_ref().is_some_and(|v| v.progress(now) < 1.0)
    }

    pub fn tap_section(&mut self, x: f32, y: f32) -> Option<bool> {
        let v = self.overview.as_mut()?;
        let &(section, _) = v.areas.iter().find(|(_, a)| a.contains(x, y))?;
        v.selected = section;
        v.right = matches!(section, Saves | Media);
        Some(true)
    }

    fn open_section(&mut self, section: Section) {
        self.open_section_at(section, 0);
    }

    pub(super) fn open_section_at(&mut self, section: Section, sel: usize) {
        let actions = section.actions(&self.data);
        let sel = sel.min(actions.len().saturating_sub(1));
        if let Some(v) = self.overview.as_mut() {
            v.selected = section;
            if section != Extras { v.right = matches!(section, Saves | Media); }
            v.return_section = None;
        }
        self.mode = Mode::Section { section, sel, actions };
    }

    pub(super) fn remember_section(&mut self, section: Section, sel: usize) {
        if let Some(v) = self.overview.as_mut() {
            v.return_section = Some((section, sel));
        }
    }

    pub(super) fn take_return_section(&mut self) -> Option<(Section, usize)> {
        self.overview.as_mut().and_then(|v| v.return_section.take())
    }

    pub(super) fn clear_return_section(&mut self) {
        if let Some(v) = self.overview.as_mut() {
            v.return_section = None;
        }
    }

    /// Leaves a card modal sheet, returning to the section it was opened from when over the overview grid.
    pub(super) fn leave_sheet(&mut self) {
        let back = if self.on_grid() { self.take_return_section() } else { None };
        match back {
            Some((section, sel)) => self.open_section_at(section, sel),
            None => self.mode = Mode::View,
        }
    }

    /// Keeps an open section or artwork action list aligned after `data.rows` or `data.artwork` refreshes.
    pub fn refresh_sheet(&mut self) {
        match &mut self.mode {
            Mode::Section { section, sel, actions } => {
                let picked = actions.get(*sel).copied();
                let next = section.actions(&self.data);
                if next.is_empty() {
                    self.mode = Mode::View;
                    return;
                }
                *sel = picked
                    .and_then(|a| next.iter().position(|x| *x == a))
                    .unwrap_or_else(|| (*sel).min(next.len().saturating_sub(1)));
                *actions = next;
            }
            Mode::Artwork(sel) => {
                if self.data.artwork.is_empty() {
                    self.leave_sheet();
                } else {
                    *sel = (*sel).min(self.data.artwork.len().saturating_sub(1));
                }
            }
            _ => {}
        }
    }

    pub(super) fn details_input(&mut self, b: Button, now: Instant) -> Option<Out> {
        if let Mode::Section { section, sel, actions } = &mut self.mode {
            let count = actions.len();
            match b {
                Button::Up => *sel = (*sel + count - 1) % count,
                Button::Down => *sel = (*sel + 1) % count,
                // L1 and R1 (and the D-pad's sides) turn to the section before or after, its first row picked.
                Button::L1 | Button::R1 | Button::Left | Button::Right => {
                    let next = section.beside(matches!(b, Button::R1 | Button::Right));
                    self.open_section_at(next, 0);
                }
                // B: back to the overview, the card of this section picked.
                Button::South => self.mode = Mode::View,
                Button::East => {
                    let (section, sel, pick) = (*section, *sel, actions[*sel]);
                    return Some(self.activate(section, sel, pick, now));
                }
                _ => {}
            }
            return Some(Out::None);
        }
        if matches!(self.mode, Mode::Slots) {
            if matches!(b, Button::East | Button::South) {
                match self.take_return_section() {
                    Some((section, sel)) => self.open_section_at(section, sel),
                    None => self.open_section(Saves),
                }
            }
            return Some(Out::None);
        }
        if !matches!(self.mode, Mode::View) || self.boxed.is_some() { return None; }
        let v = self.overview.as_mut()?;
        if v.report || self.info.is_some() {
            if matches!(b, Button::South | Button::Select) {
                v.report = false;
                let back = if b == Button::South { v.return_section.take() } else { v.return_section = None; None };
                self.info = None;
                self.focus = None;
                self.scroll = 0;
                if let Some((section, sel)) = back {
                    self.open_section_at(section, sel);
                }
                return Some(Out::None);
            }
            return None;
        }
        match b {
            Button::Right if self.data.surprise.is_some() && v.selected == Play => return Some(Out::Another),
            Button::Up | Button::Down | Button::Left | Button::Right => v.step(b),
            Button::East => {
                let section = v.selected;
                self.open_section(section);
            }
            _ => return None,
        }
        Some(Out::None)
    }

    fn activate(&mut self, section: Section, sel: usize, action: Action, now: Instant) -> Out {
        match action {
            Action::Launch => {
                self.mode = Mode::View;
                self.clear_return_section();
                Out::Play
            }
            Action::Runner => Out::RunsOn,
            Action::Profile => Out::Emulator,
            Action::Performance => Out::Emulator,
            Action::Console => Out::Console,
            Action::Slots => {
                self.remember_section(section, sel);
                self.mode = Mode::Slots;
                Out::None
            }
            Action::Description => {
                self.mode = Mode::View;
                self.remember_section(section, sel);
                self.info = Some(crate::game_info::InfoView::default());
                Out::None
            }
            Action::Facts => {
                self.mode = Mode::View;
                self.show_record();
                self.remember_section(section, sel);
                Out::None
            }
            Action::Rating => {
                if self.data.plain { return Out::None; }
                self.remember_section(section, sel);
                self.open_status();
                Out::None
            }
            Action::Note => {
                if self.data.plain { return Out::None; }
                self.remember_section(section, sel);
                self.open_note();
                Out::None
            }
            Action::Favourite => Out::Favourite,
            Action::PickSeveral => {
                self.mode = Mode::View;
                self.clear_return_section();
                Out::PickSeveral
            }
            Action::Inspect => {
                if self.data.plain { return Out::None; }
                self.open_inspect(InspectOrigin::Section(section, sel))
            }
            Action::Row(kind) => {
                if !self.data.rows.iter().any(|r| r.kind == kind) {
                    return Out::None;
                }
                if matches!(kind, RowKind::Delete | RowKind::Artwork) {
                    self.remember_section(section, sel);
                }
                self.pick_row(kind, now)
            }
        }
    }

    pub(super) fn paint_slots(&self, c: &mut Canvas, text: &mut Text) {
        use crate::save_media::{self, Kind, Layout, Slots};
        c.shade_rect(0, 0, c.w, c.h, pal().void, 225);
        let w = (c.w - 2 * MARGIN - 96).min(920);
        let (x, y) = ((c.w - w) / 2, c.h / 2 - 200);
        sheet(c, x - 48, y - 48, w + 96, 454);
        let (px, title) = text.fit_sizes(Face::Title, &[50, 42, 37], "Save states", w);
        text.draw(c, Face::Title, px, x, y + 50, pal().chalk, &title);
        let line = if let Some(s) = &self.data.saves {
            let kind = Kind::of(&s.system);
            let l = Layout::fitted(kind, s.filled.len(), w, 180);
            let slots = Slots { filled: &s.filled, ring: None, icon: save_media::Icon::None, label: None, stripe: s.stripe, numbers: true };
            save_media::paint(c, text, kind, x, y + 100, &l, &slots);
            s.summary().0
        } else {
            "No save states".into()
        };
        let line = text.fit(Face::Body, 32, &line, w);
        text.draw(c, Face::Body, 32, x, y + 342, pal().chalk, &line);
        self.paint_hints(c, text);
    }
}

pub(super) fn header_height(h: i32) -> i32 {
    (h * 29 / 100).clamp(200, 320)
}

/// Request the case at its final size, including its original aspect ratio.
pub fn detail_case_height(w: i32, h: i32, m: crate::media::Medium) -> i32 {
    let size = m.size();
    (header_height(h) - 30).min((w - 2 * MARGIN) * size.front_h / (3 * size.front.max(1)))
}

impl Card {
    pub fn paint_details(&mut self, c: &mut Canvas, text: &mut Text, front: &crate::cabinet_art::Pic,
                         edge: u32, moving: &[crate::sticker_press::Moving<'_>], corner: Option<&crate::status_corner::Corner>, hits: &mut HitMap) {
        if matches!(self.mode, Mode::Note(_)) {
            return self.paint(c, text, None, corner);
        }
        // A section's own page, also under a sheet opened from one of its rows (B on the sheet comes back to it).
        let page = match &self.mode {
            Mode::Section { section, sel, .. } => Some((*section, *sel, true)),
            Mode::View => None,
            _ => self.overview.as_ref().and_then(|v| v.return_section).map(|(section, sel)| (section, sel, false)),
        };
        if let Some((section, sel, active)) = page {
            self.paint_page(c, text, section, sel, active, corner);
            if active { self.paint_hints(c, text) } else { self.paint_sheet(c, text) }
            self.sheet_targets(hits);
            return;
        }
        let p = pal();
        c.clear(p.void);
        let left = corner.map_or(c.w - MARGIN, |k| k.paint(c, text, c.w - MARGIN, 72, p.dust));
        let room = crate::status_corner::room_left_of(left, c.w - MARGIN) - MARGIN;
        let heading = self.data.broken.as_ref().or(self.data.surprise.as_ref()).map_or("Game details", String::as_str);
        let (px, heading) = text.fit_sizes(Face::Body, &[32, 28, 24], heading, room);
        text.draw(c, Face::Body, px, MARGIN, 72, if self.data.broken.is_some() { p.alert } else { p.amber }, &heading);

        let label = header_height(c.h);
        let right = c.w - MARGIN;
        let width = front.w + 56;
        self.paint_label(c, text, None, width);
        let area = Area::new(right - width, LABEL_TOP, width, label);
        let v = self.overview.as_mut().unwrap();
        let progress = v.progress(crate::frame_clock::now());
        crate::game_box::paint_preview(c, front, area, edge, progress, moving);
        if matches!(self.mode, Mode::View) { hits.button(area, Button::Select); }

        let gap = (c.h / 58).clamp(12, 24);
        let top = LABEL_TOP + label + gap + 6;
        let bottom = crate::kit::content_bottom(c.h) - gap / 2;
        let w = c.w - 2 * MARGIN;
        let half = (w - gap) / 2;
        let row = (bottom - top - 2 * gap) / 3;
        v.areas.clear();
        for (i, section) in GRID.into_iter().enumerate() {
            let x = if i % 2 == 0 { MARGIN } else { right - half };
            let y = top + (i as i32 / 2) * (row + gap);
            let area = Area::new(x, y, if section == Extras { w } else { half }, row);
            let focused = section == v.selected;
            if matches!(self.mode, Mode::View) {
                hits.row(area, i);
                v.areas.push((section, area));
                crate::nav_probe::row(c, (x, y, area.w, row));
                if focused { crate::nav_probe::focus(c, (x, y, area.w, row)); }
            }
            tile(c, text, area, section, &self.data, focused);
        }
        self.paint_sheet(c, text);
        self.sheet_targets(hits);
    }
}

impl Card {
    /// A section's page (0.12): the game's name, the section's name and what it is for, then a calm row per action in
    /// the Settings manner, its name, a line under it and its value at the right. Rows that don't fit scroll with the
    /// selection. `active`: the page has the controls (else a sheet over it does, and nothing on it is operable).
    fn paint_page(&self, c: &mut Canvas, text: &mut Text, section: Section, sel: usize, active: bool, corner: Option<&crate::status_corner::Corner>) {
        let p = pal();
        let d = &self.data;
        c.clear(p.void);
        let left = corner.map_or(c.w - MARGIN, |k| k.paint(c, text, c.w - MARGIN, 72, p.dust));
        let room = crate::status_corner::room_left_of(left, c.w - MARGIN) - MARGIN;
        let game = text.fit_name(Face::Body, 32, &d.title, room);
        text.draw_name(c, Face::Body, 32, MARGIN, 72, p.amber, &game);

        // The section's name, and five marks at the right: where this page stands among them (L1 and R1).
        let w = c.w - 2 * MARGIN;
        let dot = type_scale::wide(12, 37);
        let marks_w = 5 * dot + 4 * dot;
        // Retro's letters come in whole steps: at 50 its name stood on the rows' step on the 1280x960 layouts and on
        // 1080 lines, so the page had no heading. One step larger there, where it fits.
        let sizes: &[u32] = if crate::retro::on() { &[64, 50, 42, 37] } else { &[50, 42, 37] };
        let (px, title) = text.fit_sizes(Face::Title, sizes, section.title(), w - marks_w - 32);
        let title_base = 72 + type_scale::px(px) as i32 + 18;
        text.draw(c, Face::Title, px, MARGIN, title_base, p.chalk, &title);
        let mid = title_base - type_scale::mid(px);
        for (i, s) in GRID.into_iter().enumerate() {
            let x = c.w - MARGIN - marks_w + i as i32 * 2 * dot;
            let (color, inset) = if s == section { (p.amber, 0) } else { (mix(p.spine, p.dust, 90), dot / 4) };
            if crate::retro::on() {
                c.rect(x + inset, mid - dot / 2 + inset, dot - 2 * inset, dot - 2 * inset, color);
            } else {
                c.disc(x + dot / 2, mid, dot / 2 - inset, color);
            }
        }
        let sub_base = title_base + type_scale::line(28, 16);
        let (spx, sub) = text.fit_sizes(Face::Body, &[28, 26, 24], section.subtitle(), w);
        text.draw(c, Face::Body, spx, MARGIN, sub_base, p.dust, &sub);

        let top = sub_base + 30;
        let bottom = crate::kit::content_bottom(c.h) - 8;
        let rows: Vec<PageRow> = section.actions(d).into_iter().map(|a| lay_row(text, d, a, w)).collect();
        let sel = sel.min(rows.len().saturating_sub(1));
        let span = |from: usize, to: usize| rows[from..=to].iter().map(|r| r.h + PAGE_GAP).sum::<i32>() - PAGE_GAP;
        // The first row shown: the earliest one from which the selection is still in view.
        let mut first = 0;
        while first < sel && span(first, sel) > bottom - top {
            first += 1;
        }
        let mut last = first;
        while last + 1 < rows.len() && span(first, last + 1) <= bottom - top {
            last += 1;
        }
        self.sheet_rows.borrow_mut().clear();
        let mut y = top;
        for (i, row) in rows.iter().enumerate().take(last + 1).skip(first) {
            let area = Area::new(MARGIN, y, w, row.h);
            if active {
                self.sheet_rows.borrow_mut().push((i, area));
                probe_row(c, (area.x, area.y, area.w, area.h), i == sel);
            }
            paint_page_row(c, text, d.stripe, area, row, active && i == sel);
            y += row.h + PAGE_GAP;
        }
        if rows.len() > last + 1 - first {
            crate::kit::scrollbar(c, top, bottom - top, first, last + 1 - first, rows.len());
        }
        c.rect(0, crate::kit::content_bottom(c.h), c.w, c.h - crate::kit::content_bottom(c.h), p.void);
    }
}

/// A row of a section page, the selected one on the label's paper as Settings' rows are.
fn paint_page_row(c: &mut Canvas, text: &mut Text, stripe: u32, a: Area, row: &PageRow, selected: bool) {
    let p = pal();
    let (x, y, w, h) = (a.x, a.y, a.w, a.h);
    if crate::retro::on() {
        if selected { crate::retro::bar(c, x, y, w, h) } else { crate::retro::notched(c, x, y, w, h, p.spine) }
    } else {
        c.rect(x, y, w, h, if selected { p.label } else { p.spine });
        if selected { lift_shadow(c, x, y + h, w, p.t); }
    }
    c.rect(x, y, STRIPE, h, if selected { stripe } else { mix(stripe, p.spine, 150) });
    let (fg, dim, value_fg) = if selected { (p.ink, p.label_dust, p.ink) } else { (p.chalk, p.dust, p.amber) };
    let tx = x + STRIPE + 28;
    let right = x + w - 28;
    let (tpx, title) = &row.title;
    let tp = type_scale::px(*tpx) as i32;
    let title_base = match &row.line {
        Some((_, _, lines)) if !lines.is_empty() => y + PAGE_PAD + tp * 4 / 5,
        _ => y + h / 2 + type_scale::mid(*tpx),
    };
    text.draw(c, Face::Title, *tpx, tx, title_base, fg, title);
    if let Some((say, shown)) = &row.value {
        let vw = say.width(text, PAGE_VALUE, shown);
        let base = title_base - tp * 7 / 20 + type_scale::mid(PAGE_VALUE);
        say.draw(c, text, PAGE_VALUE, (right - vw, base), value_fg, shown);
    }
    if let Some((say, px, lines)) = &row.line {
        let step = type_scale::line(*px, 6);
        let mut base = y + PAGE_PAD + tp + 6 + type_scale::px(*px) as i32 * 4 / 5;
        for line in lines {
            say.draw(c, text, *px, (tx, base), dim, line);
            base += step;
        }
    }
}

fn tile(c: &mut Canvas, text: &mut Text, a: Area, section: Section, d: &CardData, focused: bool) {
    let p = pal();
    let (x, y, w, h) = (a.x, a.y, a.w, a.h);
    let border = if focused { p.amber } else { mix(p.spine, p.dust, 66) };
    let fill = if focused { mix(p.spine, p.amber, 38) } else { p.spine };
    let inset = if focused { 4 } else { 2 };
    crate::retro::notched(c, x, y, w, h, border);
    crate::retro::notched(c, x + inset, y + inset, w - inset * 2, h - inset * 2, fill);
    let tx = x + 26;
    let room = w - 84;
    let color = if focused { p.amber } else { p.chalk };
    let sizes: &[u32] = if h > 190 { &[50, 42, 37, 32, 28, 24] } else if h < 115 { &[34, 30, 26, 24, 21] } else { &[40, 37, 32, 28, 24, 21] };
    let (size, title) = text.fit_sizes(Face::Title, sizes, section.title(), room);
    let sub = if h > 190 { 32 } else if h < 115 { 24 } else { 28 };
    let gap = if h >= 125 { 18 } else { 12 };
    let two = h >= type_scale::px(size) as i32 + type_scale::px(sub) as i32 + gap + 8;
    let mid = y + h / 2;
    let title_y = mid + type_scale::mid(size) - if two { type_scale::line(sub, gap) / 2 } else { 0 };
    text.draw(c, Face::Title, size, tx, title_y, color, &title);
    for j in -5i32..=5 {
        c.rect(x + w - 30 - j.abs() * 2, mid + j * 2 - 2, 5, 4, color);
    }
    if !two { return; }
    // Add complete translated phrases only. A shorter preview still opens the same actions.
    let mut labels = section.actions(d);
    match section {
        Play => labels.retain(|a| !matches!(a, Action::Runner | Action::Profile)),
        Extras => labels.sort_by_key(|a| match a { Action::Row(RowKind::Echoes | RowKind::Stickers) => 0, _ => 1 }),
        Media => labels.sort_by_key(|a| *a != Action::Row(RowKind::Manual)),
        Info => labels.sort_by_key(|a| *a != Action::Row(RowKind::Achievements)),
        _ => {}
    }
    let translating = text.translating();
    let tr = |label: &str| if translating { crate::i18n::tr(label) } else { label.to_string() };
    let mut line = String::new();
    if section == Extras {
        let mut tail = String::new();
        for (kind, short) in [(RowKind::Hide, "Hide"), (RowKind::Delete, "Delete")] {
            if labels.contains(&Action::Row(kind)) {
                let part = tr(short);
                let next = if tail.is_empty() { part } else { format!("{tail} · {part}") };
                if text.literal(|t| t.width(Face::Body, sub, &next)) <= room {
                    tail = next;
                }
            }
        }
        let mut head = String::new();
        let limit = if tail.is_empty() { 4 } else { 3 };
        for action in labels.into_iter().filter(|a| !matches!(a, Action::Row(RowKind::Delete | RowKind::Hide | RowKind::Crate))).take(limit) {
            let part = tr(action.label(d));
            let cand = if head.is_empty() { part } else { format!("{head} · {part}") };
            let full = if tail.is_empty() { cand.clone() } else { format!("{cand} · {tail}") };
            if text.literal(|t| t.width(Face::Body, sub, &full)) > room { break; }
            head = cand;
        }
        line = match (head.is_empty(), tail.is_empty()) {
            (false, false) => format!("{head} · {tail}"),
            (false, true) => head,
            (true, false) => tail,
            (true, true) => String::new(),
        };
    } else {
        for action in labels.into_iter().filter(|a| !matches!(a, Action::Row(RowKind::Delete | RowKind::Hide | RowKind::Crate))).take(4) {
            let part = tr(action.label(d));
            let next = if line.is_empty() { part } else { format!("{line} · {part}") };
            if text.literal(|t| t.width(Face::Body, sub, &next)) > room { break; }
            line = next;
        }
    }
    if !line.is_empty() {
        let base = mid + type_scale::line(size, gap) / 2 + type_scale::mid(sub);
        text.draw_name(c, Face::Body, sub, tx, base, if focused { p.chalk } else { p.dust }, &line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::TapAction;

    fn card() -> Card {
        let mut d = CardData { title: "Lunar".into(), system: "Game Boy".into(), ..Default::default() };
        for kind in [RowKind::RommSyncSaves, RowKind::Artwork, RowKind::Stickers, RowKind::Manual, RowKind::Achievements,
                     RowKind::GameOptions, RowKind::OlderSaves, RowKind::SaveVersions, RowKind::Hide, RowKind::Delete] {
            d.rows.push(CuratorRow { kind, title: format!("{kind:?}"), line: String::new() });
        }
        let mut card = Card::new(d);
        card.show_details();
        card
    }

    #[test]
    fn dpad_reaches_every_section_and_each_library_action_once() {
        let mut card = card();
        let mut seen = Vec::new();
        for (key, target) in [(None, Play), (Some(Button::Right), Saves), (Some(Button::Down), Media),
                              (Some(Button::Left), Info), (Some(Button::Down), Extras)] {
            if let Some(b) = key { card.press(b); }
            card.press(Button::East);
            let Mode::Section { section, actions, .. } = &card.mode else { panic!("no actions") };
            assert_eq!(*section, target);
            for a in actions {
                if let Action::Row(k) = a { seen.push(*k); }
            }
            card.press(Button::South);
        }
        for r in &card.data.rows { assert_eq!(seen.iter().filter(|k| **k == r.kind).count(), 1, "{r:?}"); }
        card.press(Button::Up);
        card.press(Button::East);
        card.press(Button::East);
        assert!(card.info.is_some());
    }

    #[test]
    fn saves_keeps_states_sync_history_and_conflicts_together() {
        let mut card = card();
        card.press(Button::Right);
        for (downs, kind) in [(1, RowKind::RommSyncSaves), (2, RowKind::OlderSaves), (3, RowKind::SaveVersions)] {
            card.press(Button::East);
            card.press(Button::East);
            assert!(matches!(card.mode, Mode::Slots));
            card.press(Button::South);
            for _ in 0..downs { card.press(Button::Down); }
            assert_eq!(card.press(Button::East), Out::Row(kind));
            assert!(matches!(card.mode, Mode::Section { section: Saves, sel, .. } if sel == downs));
            card.press(Button::South);
        }
    }

    /// What `card` paints at `w`x`h` as Game details: the strings with their ink, and how many pixels of the header's
    /// case (magenta) show.
    fn painted(card: &mut Card, w: u32, h: u32) -> (Vec<((i32, i32, i32, i32), String)>, usize) {
        let mut text = Text::builtin();
        let front = crate::cabinet_art::Pic::new(220, 240, 0xffff00ff);
        let mut buf = vec![0; (w * h) as usize];
        let (_, drawn) = crate::text::boxes::capture_drawn(|| {
            card.paint_details(&mut Canvas::new(&mut buf, w, h), &mut text, &front, 0x226644, &[], None, &mut HitMap::default());
        });
        let case = buf.iter().filter(|p| **p == 0xff00ff).count();
        (drawn.into_iter().map(|(r, _, s)| (r, s)).collect(), case)
    }

    fn shows(drawn: &[((i32, i32, i32, i32), String)], s: &str) -> bool {
        drawn.iter().any(|(_, d)| d == s)
    }

    /// Each of the five cards opens a page of its own over the whole screen: the overview (its case, the other cards) is
    /// gone, the page names the game and the section, says what it is for, and lists every action of the section
    /// with its line, full width.
    #[test]
    fn every_section_opens_as_a_full_page_with_every_action_and_its_line() {
        for (keys, section) in [(&[][..], Play), (&[Button::Right][..], Saves), (&[Button::Down][..], Info),
                                (&[Button::Down, Button::Right][..], Media), (&[Button::Down, Button::Down][..], Extras)] {
            let mut card = card();
            let (grid, case) = painted(&mut card, 1280, 960);
            assert!(case > 0 && shows(&grid, "Cozy extras") && shows(&grid, "Play & options"), "the overview shows its cards");
            for b in keys { card.press(*b); }
            card.press(Button::East);
            let (page, case) = painted(&mut card, 1280, 960);
            assert_eq!(case, 0, "{section:?}: the case of the overview is not under the page");
            assert!(shows(&page, "Lunar") && shows(&page, section.title()) && shows(&page, section.subtitle()), "{section:?}: {page:?}");
            for other in GRID.into_iter().filter(|s| *s != section) {
                assert!(!shows(&page, other.title()), "{section:?}: the {other:?} card is still painted");
            }
            for a in &section.actions(&card.data) {
                let (_, label) = page.iter().find(|(_, s)| s == a.label(&card.data)).unwrap_or_else(|| panic!("{section:?}: no {a:?}"));
                let ((x0, ..), _) = page.iter().find(|(_, s)| s == label).unwrap();
                assert!(*x0 < 1280 / 4, "{section:?}: {a:?} starts at {x0}, not at the page's left");
                if let Some(Say::Words(line)) = a.page_line(&card.data) {
                    if !line.is_empty() { assert!(shows(&page, &line), "{section:?}: {a:?} has no line {line:?}"); }
                }
            }
        }
    }

    /// L1 and R1 turn to the next and previous section's page (round at the ends) with its first row picked, the
    /// D-pad's sides as well; B goes back to the overview with the card of the last page picked.
    #[test]
    fn l1_and_r1_turn_the_pages_and_b_returns_to_the_card_of_the_last_one() {
        let mut card = card();
        card.press(Button::Right);
        card.press(Button::East);
        card.press(Button::Down);
        assert!(matches!(card.mode, Mode::Section { section: Saves, sel: 1, .. }));
        assert!(card.hints().contains(&("L1 R1", "Switch section")), "{:?}", card.hints());
        for (b, want) in [(Button::R1, Info), (Button::R1, Media), (Button::L1, Info), (Button::L1, Saves), (Button::L1, Play),
                          (Button::L1, Extras), (Button::R1, Play), (Button::Left, Extras), (Button::Right, Play), (Button::R1, Saves),
                          (Button::R1, Info), (Button::R1, Media)] {
            assert_eq!(card.press(b), Out::None);
            assert!(matches!(card.mode, Mode::Section { section, sel: 0, .. } if section == want), "{b:?} should open {want:?}");
            let (page, _) = painted(&mut card, 1280, 960);
            assert!(shows(&page, want.title()) && shows(&page, want.subtitle()));
        }
        assert!(!card.allows_repeat(Button::R1) && !card.allows_repeat(Button::Right) && card.allows_repeat(Button::Down));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::View) && card.on_grid());
        assert_eq!(card.overview.as_ref().map(|v| v.selected), Some(Media), "B comes back to the card of the page last open");
        // The grid goes on from there: up from Manual & media is Saves, A opens it again.
        card.press(Button::Up);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Saves, sel: 0, .. }));
    }

    /// A sheet opened from a row of a page (Save states, Status and rating) is painted over that page, not over the
    /// overview, and B on it comes back to the page on the same row.
    #[test]
    fn a_sheet_from_a_page_row_stands_over_that_page_and_b_comes_back_to_it() {
        let mut card = card();
        card.press(Button::Right);
        card.press(Button::East);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Slots));
        let (under, case) = painted(&mut card, 1280, 960);
        assert!(case == 0 && shows(&under, "Saves") && shows(&under, Saves.subtitle()) && !shows(&under, "Cozy extras"), "{under:?}");
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Saves, sel: 0, .. }));
        card.press(Button::R1);
        card.press(Button::Down);
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Status { .. }));
        let (under, case) = painted(&mut card, 1280, 960);
        assert!(case == 0 && shows(&under, Info.subtitle()) && !shows(&under, "Manual & media"), "{under:?}");
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 2, .. }));
    }

    /// Info › Full details shows the record, not a second way to the sections' actions: no Game options, no
    /// Artwork & match, no Stickers or Delete there, and Down on it never lands on such a row.
    #[test]
    fn about_the_game_lists_no_action_that_belongs_to_a_section_page() {
        let mut card = card();
        card.press(Button::Down);
        card.press(Button::East);
        card.press(Button::Down);
        card.press(Button::East);
        assert!(card.overview.as_ref().is_some_and(|v| v.report), "Full details is open");
        let mut text = Text::builtin();
        let mut buf = vec![0; 1280 * 960];
        let (_, drawn) = crate::text::boxes::capture_drawn(|| card.paint(&mut Canvas::new(&mut buf, 1280, 960), &mut text, None, None));
        assert!(drawn.iter().any(|(_, _, s)| s == "Your game"), "the record is painted");
        for row in &card.data.rows {
            assert!(!drawn.iter().any(|(_, _, s)| *s == row.title), "Full details repeats {:?}", row.kind);
        }
        for _ in 0..4 { card.press(Button::Down); }
        assert_eq!(card.focus, None, "Down scrolls the record, it picks no action row");
    }

    /// A page with more rows than its screen holds (Cozy extras with every row, 1280x720 in Large text) keeps the
    /// picked row whole above the hints, the first one and the last one alike.
    #[test]
    fn a_long_page_keeps_the_picked_row_whole_on_a_short_screen_in_large_text() {
        use crate::type_scale::{self, TextSize};
        let mut d = CardData { title: "Lunar".into(), system: "Game Boy".into(), ..Default::default() };
        for kind in [RowKind::Echoes, RowKind::Stickers, RowKind::Crate, RowKind::Delete, RowKind::Hide] {
            d.rows.push(CuratorRow { kind, title: format!("{kind:?}"), line: "A line under the name".into() });
        }
        let mut card = Card::new(d);
        card.show_details();
        card.press(Button::Down);
        card.press(Button::Down);
        card.press(Button::East);
        for size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(size);
            let bottom = crate::kit::content_bottom(720);
            for (presses, want) in [(0, "Note"), (1, "Hide")] {
                for _ in 0..presses { card.press(Button::Up); }
                let (page, _) = painted(&mut card, 1280, 720);
                let ((_, y0, _, y1), _) = page.iter().find(|(_, s)| s == want).unwrap_or_else(|| panic!("{size:?}: {want} not shown"));
                assert!(*y0 > 0 && *y1 < bottom, "{size:?}: {want} at {y0}..{y1}, the hints start at {bottom}");
                let picked = card.sheet_rows.borrow().iter().find(|(i, _)| matches!(card.mode, Mode::Section { sel, .. } if sel == *i)).map(|(_, a)| *a);
                let a = picked.expect("the picked row is in view");
                assert!(a.y + a.h <= bottom, "{size:?}: the picked row ends at {} under the hints at {bottom}", a.y + a.h);
            }
            card.press(Button::Down);
        }
        type_scale::set(TextSize::Normal);
    }

    #[test]
    fn header_case_eases_into_place_and_respects_motion() {
        use crate::{frame_clock, motion::{self, Motion}};
        let mut text = Text::builtin();
        let front = crate::cabinet_art::Pic::new(220, 240, 0xffff00ff);
        let at = frame_clock::hold();
        let mut card = card();
        let mut paint = |level, time| {
            motion::set_level(level);
            frame_clock::freeze(time);
            let mut buf = vec![0; 1280 * 960];
            card.paint_details(&mut Canvas::new(&mut buf, 1280, 960), &mut text, &front, 0x226644, &[], None, &mut HitMap::default());
            let pixels = buf.iter().filter(|p| **p == 0xff00ff).count();
            (pixels, card.animating(time))
        };
        let duration = motion::span(motion::Kind::Move, Duration::from_millis(280));
        let (first, moving) = paint(Motion::Full, at);
        let (mid, _) = paint(Motion::Full, at + duration / 2);
        let (last, busy) = paint(Motion::Full, at + duration);
        assert!(moving && !busy);
        assert!(0 < first && first < mid && mid < last, "{first}, {mid}, {last}");
        assert!(mid - first > last - mid, "most of the turn happens in the first half");
        for level in [Motion::Reduced, Motion::Off] {
            assert_eq!(paint(level, at), (last, false));
        }
        frame_clock::thaw();
        motion::set_level(Motion::Full);
    }

    /// A card opened from a shelf list offers "Pick several games" on Cozy extras, after the game's own touches and before
    /// the tidying rows (Hide stays the last one, Up from the first row); A on it closes the page and asks the shelf to
    /// start picking. A card opened anywhere else does not offer it.
    #[test]
    fn cozy_extras_offers_picking_several_games_only_from_a_shelf() {
        for offered in [true, false] {
            let mut card = card();
            card.data.pick_several = offered;
            card.press(Button::Down);
            card.press(Button::Down);
            card.press(Button::East);
            let Mode::Section { section: Extras, actions, .. } = &card.mode else { panic!("Cozy extras did not open") };
            let at = actions.iter().position(|a| *a == Action::PickSeveral);
            assert_eq!(at.is_some(), offered);
            let Some(at) = at else { continue };
            assert_eq!(actions[at - 1], Action::Row(RowKind::Stickers), "{actions:?}");
            assert_eq!(actions[at + 1], Action::Row(RowKind::Hide), "{actions:?}");
            let (drawn, _) = painted(&mut card, 1280, 720);
            assert!(shows(&drawn, "Pick several games"), "{drawn:?}");
            assert!(shows(&drawn, "Mark more games on the shelf, then change them all at once."), "{drawn:?}");
            for _ in 0..at {
                card.press(Button::Down);
            }
            assert_eq!(card.press(Button::East), Out::PickSeveral);
            assert!(matches!(card.mode, Mode::View), "the page is gone for the shelf");
        }
    }

    #[test]
    fn play_and_extras_route_to_the_selected_game_action() {
        let mut card = card();
        for (downs, out) in [(0, Out::Play), (1, Out::RunsOn), (2, Out::Emulator)] {
            card.press(Button::East);
            for _ in 0..downs { card.press(Button::Down); }
            assert_eq!(card.press(Button::East), out);
            if out != Out::Play { card.press(Button::South); }
        }
        card.press(Button::Up);
        card.press(Button::East);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Favourite);
        card.press(Button::South);
        card.press(Button::Right);
        card.press(Button::Down);
        card.press(Button::Down);
        card.press(Button::Up);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Media, .. }));
        // Up from the first row: the last, the single unified 3D Box entry; B returns to its row.
        card.press(Button::Up);
        assert_eq!(card.press(Button::East), Out::Inspect);
        assert!(card.inspect().is_some());
        assert_eq!(card.press(Button::South), Out::None);
        assert!(matches!(card.mode, Mode::Section { section: Media, .. }));
        // Manual & media must contain exactly one 3D Box entry and no separate Spin the box row.
        let Mode::Section { actions, .. } = &card.mode else { panic!() };
        let labels: Vec<&str> = actions.iter().map(|a| a.label(&card.data)).collect();
        assert_eq!(labels.iter().filter(|l| **l == "3D Box").count(), 1, "{labels:?}");
        assert!(!labels.contains(&"Spin the box"), "{labels:?}");
    }

    #[test]
    fn tapping_the_projected_case_opens_the_box_but_a_sheet_owns_its_taps() {
        let mut card = card();
        let mut text = Text::builtin();
        let mut buf = vec![0; 1280 * 960];
        let mut c = Canvas::new(&mut buf, 1280, 960);
        let mut hits = HitMap::default();
        let front = crate::cabinet_art::Pic::new(220, 260, 0xffff00ff);
        card.paint_details(&mut c, &mut text, &front, 0x226644, &[], None, &mut hits);
        let tap = hits.tap(1070.0, 255.0);
        let TapAction::Press(b) = tap else { panic!("{tap:?}") };
        card.press(b);
        assert!(card.inspect().is_some());
        card.press(Button::South);
        card.press(Button::East);
        hits.clear();
        card.paint_details(&mut c, &mut text, &front, 0x226644, &[], None, &mut hits);
        assert_ne!(hits.tap(1070.0, 255.0), TapAction::Press(Button::Select));
        assert!(buf.iter().filter(|p| **p == 0xff00ff).count() == 0, "sheet dims the case");
    }

    /// A 1920x1080 Android handheld (the Retroid Pocket Duo's top screen): a finger on the case in Game details and SELECT
    /// both open the game's box, and neither starts the game nor opens the search.
    #[test]
    fn on_a_1920x1080_android_screen_a_tap_on_the_case_and_select_open_the_box() {
        let (w, h) = crate::scaled_layout::logical_size_for((1920, 1080), true);
        let mut text = Text::builtin();
        let mut buf = vec![0; (w * h) as usize];
        let mut c = Canvas::new(&mut buf, w, h);
        let front = crate::cabinet_art::Pic::new(220, 260, 0xffff00ff);
        // The case's place as the page paints it: right of the heading, under the label's top.
        let (x, y) = ((w as i32 - MARGIN - (front.w + 56) / 2) as f32, (LABEL_TOP + header_height(h as i32) / 2) as f32);
        let finger = crate::touch::to_px((x / w as f32, y / h as f32), w, h);

        let mut tapped = card();
        let mut hits = HitMap::default();
        tapped.paint_details(&mut c, &mut text, &front, 0x226644, &[], None, &mut hits);
        let TapAction::Press(b) = hits.tap(finger.0, finger.1) else { panic!("{w}x{h}: the case is no button") };
        assert_eq!(b, Button::Select, "{w}x{h}: the case is SELECT's button");
        assert_eq!(tapped.press(b), Out::Inspect);
        assert!(tapped.inspect().is_some(), "the tap opened the rotatable 3D box");

        let mut pressed = card();
        assert_eq!(pressed.press(Button::Select), Out::Inspect, "SELECT on the pad opens the same rotatable 3D box");
        assert!(pressed.inspect().is_some());
    }

    #[test]
    fn section_subpages_return_to_their_section_while_grid_shortcuts_return_to_grid() {
        let mut d = CardData {
            title: "Lunar".into(),
            system: "Game Boy".into(),
            console_page: true,
            ..Default::default()
        };
        for kind in [RowKind::GameOptions, RowKind::Artwork, RowKind::Stickers, RowKind::Delete] {
            d.rows.push(CuratorRow { kind, title: format!("{kind:?}"), line: String::new() });
        }
        for kind in [RowKind::RefreshArtwork, RowKind::MatchGame, RowKind::ChooseCover] {
            d.artwork.push(CuratorRow { kind, title: format!("{kind:?}"), line: String::new() });
        }
        let mut card = Card::new(d);
        card.show_details();

        // Direct shortcuts from the 5-card overview return to the overview grid.
        assert_eq!(card.press(Button::Select), Out::Inspect);
        assert_eq!(card.press(Button::South), Out::Details { boxed: false });
        assert!(matches!(card.mode, Mode::View) && card.on_grid());
        card.press(Button::West);
        assert!(matches!(card.mode, Mode::Status { .. }));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::View) && card.on_grid());
        card.press(Button::North);
        assert!(matches!(card.mode, Mode::Note(_)));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::View) && card.on_grid());

        // Play & options: external overlays keep the section and row; Launch closes it.
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Play, sel: 0, .. }));
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::RunsOn);
        assert!(matches!(card.mode, Mode::Section { section: Play, sel: 1, .. }));
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Emulator);
        assert!(matches!(card.mode, Mode::Section { section: Play, sel: 2, .. }));
        // Opening a nested soft-patch picker from Game options still restores Play & options.
        card.open_patch_picker(vec![PatchRow {
            id: "none".into(), title: "Original".into(), meta: String::new(), current: true, translate_title: true,
        }]);
        assert!(matches!(card.mode, Mode::Patch { .. }));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Play, sel: 2, .. }));
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Console);
        assert!(matches!(card.mode, Mode::Section { section: Play, sel: 3, .. }));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::View) && card.on_grid());

        // Info: Overview, Full details, and Status return to Info at the same row.
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 0, .. }));
        card.press(Button::East);
        assert!(card.info.is_some());
        // A nested modal inside Overview returns to Overview first, then B returns to Info.
        card.press(Button::West);
        assert!(matches!(card.mode, Mode::Status { .. }));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::View) && card.info.is_some());
        card.press(Button::South);
        assert!(card.info.is_none());
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 0, .. }));
        card.press(Button::Down);
        card.press(Button::East);
        assert!(!card.on_grid());
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 1, .. }));
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Status { .. }));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 2, .. }));
        card.press(Button::South);

        // Manual & media: 3D Box and Artwork & match (with Choose and Choose cover) return cleanly.
        card.press(Button::Right);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Media, sel: 0, .. }));
        // Artwork & match is row 0; Choose cover keeps Mode::Artwork open for notices.
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Artwork(0)));
        card.press(Button::Down);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Row(RowKind::ChooseCover));
        assert!(matches!(card.mode, Mode::Artwork(2)));
        // Wrong game? Choose another returns to Artwork & match, then B returns to Manual & media.
        card.press(Button::Up);
        assert_eq!(card.press(Button::East), Out::ChooseGame);
        card.open_chooser(vec![ChoiceRow {
            title: "None of these".into(), meta: String::new(), choice: crate::gamedb::Choice::NoEntry, current: true,
        }]);
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Artwork(1)));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Media, sel: 0, .. }));
        // 3D Box is row 1: Y toggles fullscreen back view, B returns to 3D Box then Manual & media, SELECT goes to grid.
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Inspect);
        assert!(card.inspect().is_some() && !card.inspect().unwrap().reading());
        card.press(Button::West);
        assert!(card.inspect().is_some_and(|i| i.reading()));
        card.press(Button::South);
        assert!(card.inspect().is_some() && !card.inspect().unwrap().reading());
        assert_eq!(card.press(Button::South), Out::None);
        assert!(matches!(card.mode, Mode::Section { section: Media, sel: 1, .. }));
        assert_eq!(card.press(Button::East), Out::Inspect);
        assert_eq!(card.press(Button::Select), Out::Details { boxed: false });
        assert!(matches!(card.mode, Mode::View) && card.on_grid());

        // Cozy extras: Note, Stickers and Delete all return to Cozy extras on the same row.
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Extras, sel: 0, .. }));
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Note(_)));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Extras, sel: 0, .. }));
        card.press(Button::Down);
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Row(RowKind::Stickers));
        assert!(matches!(card.mode, Mode::Section { section: Extras, sel: 2, .. }));
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::PlanDelete);
        assert!(matches!(card.mode, Mode::Delete(_)));
        card.press(Button::South);
        assert!(matches!(card.mode, Mode::Section { section: Extras, sel: 3, .. }));
        card.press(Button::South);

        // Play › Launch closes the section sheet.
        card.press(Button::Up);
        card.press(Button::Up);
        card.press(Button::Left);
        card.press(Button::East);
        assert_eq!(card.press(Button::East), Out::Play);
        assert!(matches!(card.mode, Mode::View));
    }

    #[test]
    fn info_section_names_overview_and_full_details_and_routes_both() {
        use crate::type_scale::{self, TextSize};
        let mut d = CardData { title: "Chrono Trigger".into(), system: "SNES".into(), year: Some(1995), ..Default::default() };
        d.rows.push(CuratorRow { kind: RowKind::Achievements, title: "Achievements".into(), line: String::new() });
        let mut card = Card::new(d);
        card.show_details();

        // The Info tile preview on the 5-card overview names Overview and Full details, not Description or About the game.
        let (grid, _) = painted(&mut card, 1280, 720);
        let info_area = card.overview.as_ref().unwrap().areas.iter().find(|(s, _)| *s == Info).unwrap().1;
        let info_preview = grid.iter()
            .filter(|((x0, y0, x1, y1), s)| *x0 >= info_area.x && *x1 <= info_area.x + info_area.w && *y0 >= info_area.y && *y1 <= info_area.y + info_area.h && s != "Info")
            .map(|(_, s)| s.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(info_preview.contains("Overview") && info_preview.contains("Full details"), "Info tile preview: {info_preview:?}");
        assert!(!info_preview.contains("Description") && !info_preview.contains("About the game"), "Info tile preview: {info_preview:?}");

        // Open Info section page and verify rendered rows across layouts and text sizes.
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 0, .. }));
        for size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(size);
            for (w, h) in [(1280, 720), (1024, 768), (1280, 960), (1920, 1080)] {
                let (page, _) = painted(&mut card, w, h);
                assert!(shows(&page, "Overview"), "{size:?} {w}x{h}: missing Overview in {page:?}");
                assert!(shows(&page, "Full details"), "{size:?} {w}x{h}: missing Full details in {page:?}");
                assert!(!shows(&page, "Description") && !shows(&page, "About the game"), "{size:?} {w}x{h}: old label in {page:?}");
                let joined = page.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(" ");
                assert!(joined.contains("Story, facts and game connections."), "{size:?} {w}x{h}: missing Overview subtitle in {joined:?}");
                assert!(joined.contains("Developer, publisher, play time and more."), "{size:?} {w}x{h}: missing Full details subtitle in {joined:?}");
            }
        }
        type_scale::set(TextSize::Normal);

        // Row 0 (Overview) still opens InfoView; B returns to Info row 0.
        card.press(Button::East);
        assert!(card.info.is_some() && !card.overview.as_ref().is_some_and(|v| v.report), "Overview must open InfoView");
        card.press(Button::South);
        assert!(card.info.is_none() && matches!(card.mode, Mode::Section { section: Info, sel: 0, .. }));

        // Row 1 (Full details) still opens show_record(); B returns to Info row 1.
        card.press(Button::Down);
        card.press(Button::East);
        assert!(card.overview.as_ref().is_some_and(|v| v.report) && card.info.is_none(), "Full details must open show_record()");
        card.press(Button::South);
        assert!(!card.overview.as_ref().is_some_and(|v| v.report) && matches!(card.mode, Mode::Section { section: Info, sel: 1, .. }));
    }

    #[test]
    fn cozy_extras_tile_preview_shows_hide_and_delete_when_present_and_omits_delete_without_row() {
        use crate::type_scale::{self, TextSize};

        let make_card = |rows: &[RowKind]| {
            let mut d = CardData { title: "Chrono Trigger".into(), system: "SNES".into(), pick_several: true, ..Default::default() };
            for &kind in rows {
                let title = match kind {
                    RowKind::Echoes => "Similar games",
                    RowKind::Stickers => "Stickers",
                    RowKind::Crate => "Into the crate",
                    RowKind::Delete => "Delete from the card",
                    RowKind::Hide => "Hide from the shelf",
                    _ => "Row",
                };
                d.rows.push(CuratorRow { kind, title: title.into(), line: String::new() });
            }
            let mut c = Card::new(d);
            c.show_details();
            c
        };

        let preview_in_extras = |card: &mut Card, w: u32, h: u32| -> String {
            let (grid, _) = painted(card, w, h);
            let a = card.overview.as_ref().unwrap().areas.iter().find(|(s, _)| *s == Extras).unwrap().1;
            grid.iter()
                .filter(|((x0, y0, x1, y1), s)| *x0 >= a.x && *x1 <= a.x + a.w && *y0 >= a.y && *y1 <= a.y + a.h && s != "Cozy extras")
                .map(|(_, s)| s.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };

        // Full Linux game: Hide and Delete appear compactly in the Cozy extras tile preview across common layouts.
        let mut linux_card = make_card(&[RowKind::Echoes, RowKind::Stickers, RowKind::Crate, RowKind::Delete, RowKind::Hide]);
        for size in [TextSize::Normal, TextSize::Large] {
            type_scale::set(size);
            for (w, h) in [(1280, 720), (1920, 1080), (1280, 960), (1024, 768)] {
                let preview = preview_in_extras(&mut linux_card, w, h);
                let parts: Vec<&str> = preview.split(" · ").collect();
                assert!(parts.contains(&"Hide"), "{size:?} {w}x{h}: missing Hide in {preview:?}");
                assert!(parts.contains(&"Delete"), "{size:?} {w}x{h}: missing Delete in {preview:?}");
                assert!(!preview.contains("Delete from the card") && !preview.contains("Hide from the shelf") && !preview.contains("Into the crate"),
                    "{size:?} {w}x{h}: long or excluded label in {preview:?}");
            }
        }
        type_scale::set(TextSize::Normal);

        // Inside the Cozy extras section page, the full row labels stay unchanged.
        linux_card.press(Button::Down);
        linux_card.press(Button::Down);
        linux_card.press(Button::East);
        assert!(matches!(linux_card.mode, Mode::Section { section: Extras, .. }));
        let Mode::Section { actions, .. } = &linux_card.mode else { panic!() };
        let labels: Vec<&str> = actions.iter().map(|a| a.label(&linux_card.data)).collect();
        assert!(labels.contains(&"Delete from the card") && labels.contains(&"Hide from the shelf"), "{labels:?}");
        // Jump to the bottom rows so they are scrolled into view and painted with their full labels.
        linux_card.press(Button::Up);
        let (page, _) = painted(&mut linux_card, 1280, 960);
        assert!(shows(&page, "Delete from the card") && shows(&page, "Hide from the shelf"), "{page:?}");

        // Android parity: without RowKind::Delete, the Cozy extras preview shows Hide and never Delete.
        let mut android_card = make_card(&[RowKind::Echoes, RowKind::Stickers, RowKind::Hide]);
        for (w, h) in [(1280, 720), (1920, 1080), (1280, 960), (1024, 768)] {
            let preview = preview_in_extras(&mut android_card, w, h);
            let parts: Vec<&str> = preview.split(" · ").collect();
            assert!(parts.contains(&"Hide"), "Android {w}x{h}: missing Hide in {preview:?}");
            assert!(!parts.contains(&"Delete"), "Android {w}x{h}: unexpected Delete in {preview:?}");
        }

        // Card without Hide or Delete shows neither.
        let mut minimal_card = make_card(&[RowKind::Stickers]);
        let preview = preview_in_extras(&mut minimal_card, 1280, 720);
        assert!(!preview.contains("Hide") && !preview.contains("Delete"), "minimal: {preview:?}");

        // Crate games show "Put on shelf" via RowKind::Crate: omitted from the compact preview tile, placed after
        // PickSeveral inside the Cozy extras section with its full label.
        let mut put_card = Card::new(CardData {
            title: "Chrono Trigger".into(),
            system: "SNES".into(),
            pick_several: true,
            rows: vec![
                CuratorRow { kind: RowKind::Stickers, title: "Stickers".into(), line: String::new() },
                CuratorRow { kind: RowKind::Crate, title: "Put on shelf".into(), line: "Take it out of the crate onto a free spot".into() },
                CuratorRow { kind: RowKind::Hide, title: "Hide from the shelf".into(), line: String::new() },
            ],
            ..Default::default()
        });
        put_card.show_details();
        let preview = preview_in_extras(&mut put_card, 1280, 720);
        assert!(!preview.contains("Put on shelf"), "Put on shelf must stay out of compact preview: {preview:?}");
        let extras_actions = Extras.actions(&put_card.data);
        let pick_at = extras_actions.iter().position(|a| *a == Action::PickSeveral).expect("PickSeveral");
        let crate_at = extras_actions.iter().position(|a| *a == Action::Row(RowKind::Crate)).expect("Crate row");
        assert!(pick_at < crate_at, "PickSeveral stays before RowKind::Crate: {extras_actions:?}");
        assert_eq!(Action::Row(RowKind::Crate).label(&put_card.data), "Put on shelf");
    }
}
