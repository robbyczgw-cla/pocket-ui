//! The Cabinet's Trophies shelf (Cozy extras → Trophies, `pocket_ui::trophies`): the games with a RetroAchievements
//! cup, standing as their cups, grouped by console under the console's plaque, the selected one in a soft light. A
//! game there is the game: the top board shows its case, console and TV, A plays it, X opens its card.
//! The Shelf look shows a console's cups after its bookend instead (`room_props::deco_for`).

use std::rc::Rc;

use pocket_ui::cabinet_art::{self as art, Pic};
use pocket_ui::gfx::Canvas;
use pocket_ui::media::{self, Prop};
use pocket_ui::text::Face;
use pocket_ui::trophies::Cup;

use pocket_ui::palette::pal;

use super::{App, Item};

/// Room between two cups on the Trophies shelf, in template pixels at the shelf's scale.
const CUP_GAP: f32 = 6.0;
/// Room between two consoles' groups.
const GROUP_GAP: f32 = 16.0;

impl App {
    /// The cups now (none with the extra off): the room's earned cups (`room_earned`), read again every 20 s.
    pub(crate) fn cups(&mut self) -> Rc<pocket_ui::room_deco::Earned> {
        self.room_earned()
    }

    /// The Trophies shelf's items: each cup's game, in the cups' order (`trophies::order`).
    pub(crate) fn trophy_items(&mut self) -> Vec<Item> {
        let earned = self.cups();
        self.items_of_cups(&earned.cups)
    }

    fn items_of_cups(&self, cups: &[Cup]) -> Vec<Item> {
        cups.iter().filter_map(|c| self.item_of_rom(&c.system, &c.rom)).collect()
    }

    /// The cups changed while the Trophies shelf is open: its list again, the selection staying on the same game (or
    /// the nearest place when that game's cup is gone).
    pub(crate) fn trophy_items_again(&mut self, cups: &[Cup]) {
        if self.screen != super::Screen::Trophies {
            return;
        }
        let was = self.items.get(self.sel).copied();
        self.items = self.items_of_cups(cups);
        let at = was.and_then(|it| self.items.iter().position(|i| *i == it)).unwrap_or(self.sel);
        self.sel = at.min(self.items.len().saturating_sub(1));
        self.prev_sel = self.sel;
    }

    /// The library's item for `rom` on `system`'s shelf.
    fn item_of_rom(&self, system: &str, rom: &std::path::Path) -> Option<Item> {
        let s = self.systems.iter().position(|sys| sys.name == system)?;
        let g = self.systems[s].games.iter().position(|g| g.path == rom)?;
        Some(Item::Game(s, g))
    }

    /// The cup of the game at `rom`, if it has one (from the cups as last read: `room_earned`).
    pub(crate) fn cup_of(&self, rom: &std::path::Path) -> Option<Cup> {
        self.cabinet.room.cups().iter().find(|c| c.rom == rom).cloned()
    }

    /// "Gold · every achievement" for the game at `rom` (the Trophies shelf's meta line), in the interface's language.
    pub(crate) fn cup_line(&self, rom: &std::path::Path) -> Option<String> {
        self.cup_of(rom).map(|c| pocket_ui::i18n::tr(c.tier.english()))
    }

    /// The Trophies shelf's cases and the size each cup stands in (screen pixels at the shelf's scale), the gap, and
    /// the room over the cups for the plaques. Each console's group is at least as wide as its plaque and its name tab
    /// (half the extra room before its first cup, half before the next group's), so two tabs never meet.
    pub(crate) fn trophy_shelf(&mut self) -> (Vec<pocket_ui::cabinet::Case>, Vec<(i32, i32)>, i32, i32, i32) {
        let earned = self.cups();
        let f = media::shelf_scale();
        let k = f * media::CUP_SCALE;
        let gap = (CUP_GAP * k) as i32;
        // The cups by console group: (system, [(item, w, h)]).
        let mut groups: Vec<(String, Vec<(Item, i32, i32)>)> = Vec::new();
        for c in &earned.cups {
            let Some(item) = self.item_of_rom(&c.system, &c.rom) else { continue };
            let pic = self.room_prop_pic(Prop::Cup(c.tier), &earned, f);
            match groups.last_mut() {
                Some((sys, list)) if *sys == c.system => list.push((item, pic.w, pic.h)),
                _ => groups.push((c.system.clone(), vec![(item, pic.w, pic.h)])),
            }
        }
        let plaque_w = self.plaque_pic("snes", k).w;
        let (mut cases, mut sizes) = (Vec::new(), Vec::new());
        let mut carry = 0;
        for (g, (system, list)) in groups.iter().enumerate() {
            let cups_w: i32 = list.iter().map(|(_, w, _)| w).sum::<i32>() + gap * (list.len() as i32 - 1);
            let label = self.plaque_label(system, list.len());
            let needed = plaque_w.max(self.text.width(Face::Body, tab_text(f), &label) + 12) + gap;
            let half = ((needed - cups_w).max(0) + 1) / 2;
            for (i, (item, w, h)) in list.iter().enumerate() {
                // A wider step between two consoles' groups, and the group's own room: on the first cup's left.
                let extra = if i == 0 { half + carry + if g > 0 { ((GROUP_GAP - CUP_GAP) * k) as i32 } else { 0 } } else { 0 };
                cases.push(pocket_ui::cabinet::Case { item: *item, ff: self.form_factor(*item), medium: self.medium(*item) });
                sizes.push((w + extra, *h));
            }
            carry = half;
        }
        let plaque_h = self.plaque_pic("snes", k).h;
        let above = plaque_h + tab_h(f) + (14.0 * k) as i32;
        // The last group's half after its cups: room at the shelf's end, so its tab can scroll into view.
        (cases, sizes, gap, above, carry)
    }

    /// A plaque's tab: the console's short name and its count ("SNES · 3").
    fn plaque_label(&self, system: &str, n: usize) -> String {
        let full = self.systems.iter().find(|s| s.name == system).map_or(system, |s| s.fullname.as_str());
        format!("{} · {n}", short_name(system, full))
    }

    /// The cup standing for the Trophies shelf's case `item`, and how far right of its slot it stands (the group gap).
    pub(crate) fn trophy_pic(&mut self, item: Item, slot_w: i32) -> Option<(Rc<Pic>, i32)> {
        let Item::Game(s, g) = item else { return None };
        let rom = self.systems.get(s)?.games.get(g)?.path.clone();
        let cup = self.cup_of(&rom)?;
        let earned = self.cups();
        let pic = self.room_prop_pic(Prop::Cup(cup.tier), &earned, media::shelf_scale());
        let off = (slot_w - pic.w).max(0);
        Some((pic, off))
    }

    /// The console plaques above the Trophies shelf's groups, each centred over its cups with the console's short name
    /// and count on a tab, on the back wall between `top` and the cups; a plaque whose plaque or tab would cross the
    /// walls (`clip_x`) waits for the scroll. The groups' spans and tab widths are worked out once per shelf
    /// (`CabinetUi::trophy_spans`, made again with the shelves), not every frame. `clip_y` is the cabinet's (under the
    /// top board): the shelf above the selected one stands behind that board, and its plaques and tabs with it
    /// (before, on the shelf under Trophies they hung over the showcase, beside the case out of the shelf).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_trophy_plaques(&mut self, c: &mut Canvas, s: usize, inner_x: i32, scroll: i32, top: i32, floor: i32, clip_x: (i32, i32), clip_y: (i32, i32), shade: u32) {
        let (from_y, to_y) = (clip_y.0.max(top), clip_y.1.min(floor));
        if from_y >= to_y {
            return;
        }
        let f = media::shelf_scale();
        // Text size or style changed since the shelf was laid out: its tabs and the room kept for them are made again.
        let typo = typography();
        if self.cabinet.trophy_typography != Some(typo) {
            self.cabinet.trophy_typography = Some(typo);
            if self.cabinet.trophy_spans.is_some() {
                self.cabinet.dirty = true;
            }
            self.cabinet.trophy_spans = None;
        }
        if self.cabinet.trophy_spans.is_none() {
            let spans = self.trophy_spans(s, f);
            self.cabinet.trophy_spans = Some(spans.into());
        }
        let Some(spans) = self.cabinet.trophy_spans.clone() else { return };
        let tab_h = tab_h(f);
        for span in spans.iter() {
            let cx = inner_x - scroll + (span.from + span.to) / 2;
            let half = (span.tab_w + 12).max(span.plaque_w) / 2;
            if cx - half < clip_x.0 || cx + half > clip_x.1 {
                continue;
            }
            let plaque = self.plaque_pic(&span.system, f * media::CUP_SCALE);
            let y_tab = floor - span.tallest - (8.0 * f * media::CUP_SCALE) as i32 - tab_h;
            let y_plaque = (y_tab - 3 - plaque.h).max(top + 4);
            art::blit(c, &plaque, cx - plaque.w / 2, y_plaque, shade, (from_y, to_y));
            // The tab only whole (a rect and a line of text have no clip of their own).
            if y_tab >= from_y && y_tab + tab_h <= to_y {
                c.rect(cx - span.tab_w / 2 - 6, y_tab, span.tab_w + 12, tab_h, pal().label);
                self.text.draw(c, Face::Body, tab_text(f), cx - span.tab_w / 2, y_tab + tab_h - 6, pal().ink, &span.label);
            }
            if y_plaque + plaque.h > from_y {
                pocket_ui::scene_check::put(format!("the plaque of {}", span.system), cx - plaque.w / 2, y_plaque, plaque.w, plaque.h, pocket_ui::scene_check::Rests::Hung, true);
            }
        }
    }

    /// Each console group of the Trophies shelf `s`: where its cups stand (shelf coordinates, the cups themselves, not
    /// their slots' room), its tallest cup, its label and the label's and plaque's widths.
    fn trophy_spans(&mut self, s: usize, f: f32) -> Vec<TrophySpan> {
        let mut out: Vec<TrophySpan> = Vec::new();
        let n = self.cabinet.cab.shelves.get(s).map_or(0, |sh| sh.cases.len());
        for i in 0..n {
            let shelf = &self.cabinet.cab.shelves[s];
            let (item, slot_x, slot_w) = (shelf.cases[i].item, shelf.x(i), shelf.spine(i));
            let Item::Game(sys, _) = item else { continue };
            let Some(system) = self.systems.get(sys).map(|x| x.name.clone()) else { continue };
            let Some((pic, off)) = self.trophy_pic(item, slot_w) else { continue };
            let (x0, x1) = (slot_x + off, slot_x + off + pic.w);
            match out.last_mut() {
                Some(sp) if sp.system == system => {
                    sp.to = x1;
                    sp.count += 1;
                    sp.tallest = sp.tallest.max(pic.h);
                }
                _ => out.push(TrophySpan { system, from: x0, to: x1, count: 1, tallest: pic.h, label: String::new(), tab_w: 0, plaque_w: 0 }),
            }
        }
        let tallest = out.iter().map(|sp| sp.tallest).max().unwrap_or(0);
        for sp in &mut out {
            sp.tallest = tallest; // one line for every plaque
            sp.label = self.plaque_label(&sp.system, sp.count);
            sp.tab_w = self.text.width(Face::Body, tab_text(f), &sp.label);
            sp.plaque_w = self.plaque_pic(&sp.system, f * media::CUP_SCALE).w;
        }
        out
    }

    /// A console's plaque: the wood plaque with its plate in the console's colours (made once per console and scale).
    fn plaque_pic(&mut self, system: &str, f: f32) -> Rc<Pic> {
        let key = (system.to_string(), (f * 100.0) as i32);
        if let Some(p) = self.cabinet.room_plaques.get(&key) {
            return p.clone();
        }
        let p = Rc::new(pocket_ui::trophies::plaque(system, f));
        self.cabinet.room_plaques.insert(key, p.clone());
        p
    }
}

/// What the tabs' widths depend on besides the shelf: the text size and the letters.
pub(crate) type Typography = (pocket_ui::type_scale::TextSize, pocket_ui::font_style::FontStyle, pocket_ui::font_style::RetroLetters);

fn typography() -> Typography {
    (pocket_ui::type_scale::get(), pocket_ui::font_style::get(), pocket_ui::font_style::retro_letters())
}

/// The plaque's name tab: its text size and height at the shelf's scale `f`.
fn tab_text(f: f32) -> u32 {
    (16.0 * f / media::SHORT_SHELF_SCALE).round().max(12.0) as u32
}

fn tab_h(f: f32) -> i32 {
    tab_text(f) as i32 + 8
}

/// A console's name short enough for a plaque's tab: the system's folder name in capitals when short, else its full name.
fn short_name(folder: &str, full: &str) -> String {
    match folder {
        "snes" | "sfc" => "SNES".into(),
        "nes" | "fc" | "famicom" => "NES".into(),
        "n64" => "N64".into(),
        "gb" => "GB".into(),
        "gbc" => "GBC".into(),
        "gba" => "GBA".into(),
        "nds" => "DS".into(),
        "psx" => "PS1".into(),
        "ps2" => "PS2".into(),
        "psp" => "PSP".into(),
        "megadrive" | "genesis" => "MD".into(),
        "mastersystem" => "SMS".into(),
        "gamegear" => "GG".into(),
        "gc" | "gamecube" => "GC".into(),
        "dreamcast" => "DC".into(),
        "saturn" => "Saturn".into(),
        _ if full.chars().count() <= 10 => full.to_string(),
        _ => folder.to_uppercase().chars().take(6).collect(),
    }
}

/// A console's group on the Trophies shelf, for its plaque (`App::trophy_spans`).
#[derive(Clone, Debug)]
pub(crate) struct TrophySpan {
    pub system: String,
    pub from: i32,
    pub to: i32,
    pub count: usize,
    pub tallest: i32,
    pub label: String,
    pub tab_w: i32,
    pub plaque_w: i32,
}

/// How long a new cup's arrival lasts.
pub(crate) const ARRIVAL: f32 = pocket_ui::trophies::ARRIVAL;

/// A new cup arriving on the Trophies shelf: whose and since when.
#[derive(Clone, Debug)]
pub(crate) struct Arrival {
    pub rom: std::path::PathBuf,
    pub at: std::time::Instant,
    /// The cup's brightest spots for its stars, found on the first frame.
    pub glints: Option<Vec<(i32, i32)>>,
}

/// The cups the player has been shown (`trophies::Seen`), kept in `<data>/achievements/trophies-seen`.
fn seen_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("achievements").join("trophies-seen")
}

impl App {
    /// On the Trophies shelf: a cup new to the player (a new game's or a better one) arrives, once (remembered across
    /// starts). The first time Trophies is on, the newest cup arrives, so the shelf is never just switched on silently.
    pub(crate) fn trophy_arrival_check(&mut self, now: std::time::Instant) {
        // An arrival that has played makes room for the next (only the first one played per session).
        if self.cabinet.arrival.as_ref().is_some_and(|a| now.saturating_duration_since(a.at).as_secs_f32() >= ARRIVAL) {
            self.cabinet.arrival = None;
        }
        if self.screen != super::Screen::Trophies || self.cabinet.arrival.is_some() {
            return;
        }
        // Looked at once per set of cups (`trophies::key`, kept by `room_earned`), not on every frame of the shelf
        // (the whole collection was copied each frame while scrolling).
        let earned = self.cups();
        let key = self.cabinet.room.cups_key;
        if key.is_some() && self.cabinet.arrival_checked == key {
            return;
        }
        self.cabinet.arrival_checked = key;
        let data = self.data_dir.clone();
        let seen = self.cabinet.trophies_seen.get_or_insert_with(|| {
            pocket_ui::trophies::seen_parse(&std::fs::read_to_string(seen_path(&data)).unwrap_or_default())
        });
        let Some(cup) = pocket_ui::trophies::newest_new(&earned.cups, seen).cloned() else { return };
        // Every cup there is now counts as shown: one arrival, for the newest.
        *seen = earned.cups.iter().map(|c| (c.rom.clone(), c.tier)).collect();
        let _ = pocket_ui::fsutil::write_atomic(&seen_path(&data), pocket_ui::trophies::seen_text(seen).as_bytes());
        // Snapshots stand still: their arrival is the one `POCKETUI_SNAPSHOT_ARRIVAL_MS` names (`trophy_arrival_ms`).
        let at = match std::env::var("POCKETUI_SNAPSHOT_ARRIVAL_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            Some(ms) => now - std::time::Duration::from_millis(ms),
            None => now,
        };
        self.cabinet.arrival = Some(Arrival { rom: cup.rom.clone(), at, glints: None });
        // The shelf opens on the new cup: its name and what it is for in the title.
        if let Some(item) = self.item_of_rom(&cup.system, &cup.rom) {
            if let Some(pos) = self.items.iter().position(|it| *it == item) {
                self.select(pos);
            }
        }
    }

    /// Seconds into the arrival of the cup of `item`, while it lasts.
    pub(crate) fn arriving(&self, item: Item, now: std::time::Instant) -> Option<f32> {
        let a = self.cabinet.arrival.as_ref()?;
        let Item::Game(s, g) = item else { return None };
        let rom = &self.systems.get(s)?.games.get(g)?.path;
        let t = now.saturating_duration_since(a.at).as_secs_f32();
        (*rom == a.rom && t < ARRIVAL).then_some(t)
    }

    /// The cup `cup` arriving, `t` seconds in (`trophies::paint_arrival`), its stars on its brightest spots, found once
    /// per arrival and kept on it.
    pub(crate) fn paint_cup_arrival(&mut self, c: &mut Canvas, cup: &Pic, x: i32, floor: i32, f: f32, t: f32, clip: (i32, i32)) {
        let spots = match self.cabinet.arrival.as_ref().and_then(|a| a.glints.clone()) {
            Some(g) => g,
            None => {
                let g = pocket_ui::trophies::glints(cup, f);
                if let Some(a) = self.cabinet.arrival.as_mut() {
                    a.glints = Some(g.clone());
                }
                g
            }
        };
        pocket_ui::trophies::paint_arrival(c, cup, x, floor, f, t, clip, &spots);
    }
}
