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
        }
        if self == Play {
            if d.port.is_some() { actions.push(Performance); }
            if d.console_page { actions.push(Console); }
        }
        if self == Media {
            actions.push(BoxView);
        }
        actions
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Launch, Runner, Performance, Console, Slots, Description, Facts, Rating, Note, Favourite, BoxView, Row(RowKind),
}

impl Action {
    pub(super) fn label(self, d: &CardData) -> &str {
        match self {
            Self::Launch if d.continue_at.is_some() && !d.hardcore => "Resume",
            Self::Launch => "Play",
            Self::Runner => "Runs on",
            Self::Performance => "Performance",
            Self::Console => "Console page",
            Self::Slots => "Save states",
            Self::Description => "Description",
            Self::Facts => "About the game",
            Self::Rating => "Status and rating",
            Self::Note => "Note",
            Self::Favourite if d.favorite => "Remove from Favourites",
            Self::Favourite => "Add to Favourites",
            Self::BoxView => "3D Box",
            Self::Row(kind) => d.rows.iter().find(|r| r.kind == kind).map_or("", |r| r.title.as_str()),
        }
    }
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

    /// The game's 3D box straight from the shelf (X held, R3; `box_key`), its details behind it for SELECT; B goes back to
    /// the shelf. False when the game has no box (`plain`): the details stay in front.
    pub fn show_box(&mut self) -> bool {
        if self.overview.is_none() {
            self.show_details();
        }
        if self.data.plain {
            return false;
        }
        self.boxed = Some(crate::game_box::BoxView::new());
        self.box_from_shelf = true;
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
        self.boxed.is_none() && self.info.is_none() && self.overview.as_ref().is_some_and(|v| !v.report)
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
                Button::Up | Button::Left => *sel = (*sel + count - 1) % count,
                Button::Down | Button::Right => *sel = (*sel + 1) % count,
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
            Action::BoxView => {
                if self.data.plain { return Out::None; }
                self.mode = Mode::View;
                self.remember_section(section, sel);
                self.boxed = Some(crate::game_box::BoxView::new());
                self.box_from_shelf = false;
                self.focus = None;
                Out::Details { boxed: true }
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
    let gap = if h >= 125 { 18 } else { 6 };
    let dy = (type_scale::line(size, gap) + type_scale::line(sub, gap)) / 2;
    let two = h >= dy * 2 + 8;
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
        Play => labels.retain(|a| *a != Action::Runner),
        Extras => labels.sort_by_key(|a| match a { Action::Row(RowKind::Echoes | RowKind::Stickers) => 0, _ => 1 }),
        Media => labels.sort_by_key(|a| *a != Action::Row(RowKind::Manual)),
        Info => labels.sort_by_key(|a| *a != Action::Row(RowKind::Achievements)),
        _ => {}
    }
    let mut line = String::new();
    for action in labels.into_iter().filter(|a| !matches!(a, Action::Row(RowKind::Delete | RowKind::Hide | RowKind::Crate))).take(4) {
        let label = action.label(d);
        let part = if text.translating() { crate::i18n::tr(label) } else { label.to_string() };
        let next = if line.is_empty() { part } else { format!("{line} · {part}") };
        if text.literal(|t| t.width(Face::Body, sub, &next)) > room { break; }
        line = next;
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
        card.press(Button::Up);
        assert_eq!(card.press(Button::East), Out::Details { boxed: true });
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
        assert!(card.boxed.is_some());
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
        assert_eq!(tapped.press(b), Out::Details { boxed: true });
        assert!(tapped.boxed.is_some(), "the tap opened the box");

        let mut pressed = card();
        assert_eq!(pressed.press(Button::Select), Out::Details { boxed: true }, "SELECT on the pad opens the same box");
        assert!(pressed.boxed.is_some());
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
        assert_eq!(card.press(Button::Select), Out::Details { boxed: true });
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

        // Info: Description, About the game, and Status return to Info at the same row.
        card.press(Button::Down);
        card.press(Button::East);
        assert!(matches!(card.mode, Mode::Section { section: Info, sel: 0, .. }));
        card.press(Button::East);
        assert!(card.info.is_some());
        // A nested modal inside Description returns to Description first, then B returns to Info.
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
        // 3D Box is row 1: nested Status returns to 3D Box, B returns to Manual & media, SELECT goes to grid.
        card.press(Button::Down);
        assert_eq!(card.press(Button::East), Out::Details { boxed: true });
        card.press(Button::West);
        assert!(matches!(card.mode, Mode::Status { .. }));
        card.press(Button::South);
        assert!(card.boxed.is_some() && matches!(card.mode, Mode::View));
        assert_eq!(card.press(Button::South), Out::Details { boxed: false });
        assert!(matches!(card.mode, Mode::Section { section: Media, sel: 1, .. }));
        assert_eq!(card.press(Button::East), Out::Details { boxed: true });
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
}
