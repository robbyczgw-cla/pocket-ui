//! Part of the pocket-ui binary: the touch keyboard on the lower screen (`pocket_ui::touch_keys`, docs/DUAL-SCREEN.md).
//! On a handheld whose second screen is a touch screen below (the RG DS Plus, Android's Retroid Pocket Duo and AYN Thor),
//! typing the game search puts its keys there: large keys for the thumbs and a line of what is typed and found over
//! them, while the screen above keeps the search's list on its whole height. The gamepad types on as well: its cursor
//! is the key shown lit below.
//!
//! The keys are there while the search is on its keys (`Focus::Keys`) and the lower screen is lit at rest. B, SELECT, Done (to
//! the list) or a game started take them away: the lower screen shows what it showed before (Game info, Game box,
//! Achievements) at once, and the next time they open as letters without Shift. A touch Android takes back types
//! nothing and leaves no key pressed. One screen, a TV beside or a lower screen switched off: nothing here runs.

use pocket_ui::gfx::Canvas;
use pocket_ui::keyboard::{Key, Special};
use pocket_ui::palette::pal;
use pocket_ui::search_page::Focus;
use pocket_ui::text::Face;
use pocket_ui::touch::Phase;
use pocket_ui::touch_keys::{self, Board, Layer, Layout, TouchKey};

use super::App;

/// What the lower screen showed last of the keys: painted again when any of it changed.
type Shown = (String, bool, Layer, bool, Option<usize>, Option<(usize, usize)>, usize, bool, bool);

/// The keys below: their board, where they were painted, and the gamepad's cursor as last followed.
#[derive(Default)]
pub(crate) struct LowerKeys {
    pub(crate) board: Board,
    /// The keys as last painted, in the canvas's units.
    pub(crate) layout: Option<Layout>,
    /// The gamepad's key (row and column of the search's keyboard) the board last followed.
    pad_seen: Option<(usize, usize)>,
    /// The gamepad moved over the keys since they came or since the last touch: its key is shown lit below.
    pad_used: bool,
    /// What was painted (`Shown`), or None while the keys are not below.
    shown: Option<Shown>,
    /// Snapshots and tests: the keys count as below without a second window (`--snapshot second:keys:…`, `search:…:below`).
    pub(crate) forced: bool,
}

/// A thumb's size on a panel whose millimetres are known (`console_deck::TOUCH_MM`, 9 mm), and Android's 48 dp.
const THUMB_MM: f32 = pocket_ui::console_deck::TOUCH_MM;
const DP48_MM: f32 = 48.0 / 160.0 * 25.4;

/// The heights of the keys' words: letters and digits, and the words of the wide keys.
const CHAR_PX: [u32; 6] = [64, 56, 50, 44, 37, 32];
const WORD_PX: [u32; 7] = [50, 44, 37, 32, 28, 24, 20];

/// Whether the search keyboard moves to the lower screen (hiding the upper on-screen keyboard): requires the lower
/// display to be lit at rest, a built-in touch panel, AND an active drawing surface when one is tracked (`surface`,
/// `Some(false)` on Android when the Presentation lost its surface so both keyboards can never vanish together).
pub(crate) fn lower_keys_below_with(forced: bool, lit_at_rest: bool, touch_screen: bool, surface: Option<bool>) -> bool {
    forced || (lit_at_rest && touch_screen && surface.unwrap_or(true))
}

impl App {
    /// The lower screen is a touch screen: the RG DS Plus's (or a second output named for testing), or on Android a panel
    /// built into the handheld (the Duo's, the Thor's), never a TV or a monitor.
    pub(crate) fn lower_touch_screen(&self) -> bool {
        #[cfg(all(target_os = "android", feature = "handheld"))]
        return self.android_second_built_in();
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        return pocket_ui::second_screen::Panels::current().is_some()
            || std::env::var_os(pocket_ui::second_screen::ENV).is_some_and(|v| !v.is_empty());
    }

    /// The search's keys are on the lower screen now: the search is on its keys, no game runs and the lower touch screen
    /// is lit at rest (not playing a start or an eject).
    pub(crate) fn lower_keys_on(&self) -> bool {
        self.find.page.as_ref().is_some_and(|p| p.focus == Focus::Keys) && self.lower_keys_below()
    }

    /// The keys of a search on its keys would be on the lower screen: no game runs or starts and the lower touch screen
    /// is lit at rest with an active drawing surface. For the painting of the search, which holds its page while it paints (`App::paint_search`).
    pub(crate) fn lower_keys_below(&self) -> bool {
        if self.running.is_some() || self.launch_at.is_some() {
            return false;
        }
        #[cfg(all(target_os = "android", feature = "handheld"))]
        let surface = Some(self.android_second_has_surface());
        #[cfg(not(all(target_os = "android", feature = "handheld")))]
        let surface = None;
        lower_keys_below_with(self.lower_keys.forced, self.second_lit_at_rest(), self.lower_touch_screen(), surface)
    }

    /// What the keys below show now (None: not below): painted again when it changes (`lower_keys_tick`).
    fn lower_keys_now(&self) -> Option<Shown> {
        if !self.lower_keys_on() {
            return None;
        }
        let page = self.find.page.as_ref()?;
        let b = &self.lower_keys.board;
        Some((page.kb.text.clone(), page.kept, b.layer, b.shift, b.pressed, Some((page.kb.row, page.kb.col)), page.hits.len(), page.closest, page.waiting()))
    }

    /// From `second_screen_tick`: the lower screen is painted again when the keys come, go or change (a key typed with
    /// the gamepad, a result count); when they go, they are as they open next time (letters, no Shift).
    pub(crate) fn lower_keys_tick(&mut self) {
        let now = self.lower_keys_now();
        if now == self.lower_keys.shown {
            return;
        }
        if now.is_none() {
            self.lower_keys.board.reset();
            self.lower_keys.layout = None;
            self.lower_keys.pad_seen = None;
            self.lower_keys.pad_used = false;
            println!("lower keys: away, the lower screen shows its own view again");
        } else if self.lower_keys.shown.is_none() {
            println!("lower keys: on the lower screen");
        }
        self.lower_keys.shown = now;
        if let Some(sec) = self.second.as_ref() {
            sec.window.request_redraw();
        }
    }

    /// A finger on the keys below at `(x, y)` in the canvas's units: the key under it shows pressed, the lift types it
    /// into the search as the keys above would (the list follows at once, above).
    pub(crate) fn lower_keys_touch(&mut self, phase: Phase, (x, y): (f32, f32)) {
        let Some(layout) = self.lower_keys.layout.as_ref() else { return };
        // A finger types now: the gamepad's key is lit again when the gamepad moves.
        self.lower_keys.pad_used = false;
        let edit = self.lower_keys.board.touch(layout, phase, (x, y));
        if let Some(edit) = edit {
            let Some(page) = self.find.page.as_mut() else { return };
            let action = page.edit(edit);
            println!("lower keys: {edit:?} → {:?}, {} games, {:?}", page.kb.text, page.hits.len(), page.focus);
            self.marquee.restart();
            self.search_action(action);
            self.request_redraw();
        }
        if let Some(sec) = self.second.as_ref() {
            sec.window.request_redraw();
        }
    }

    /// The touch below was taken back (Android's ACTION_CANCEL): nothing typed, no key left pressed.
    pub(crate) fn lower_keys_cancel(&mut self) {
        self.lower_keys.board.cancel();
        if let Some(sec) = self.second.as_ref() {
            sec.window.request_redraw();
        }
    }

    /// The gamepad's cursor on the search's keyboard as a key of the board: the same letter, digit, Space, Delete or
    /// Done (the search's Done goes to the list, as the board's).
    fn lower_keys_pad_key(&self) -> Option<TouchKey> {
        let page = self.find.page.as_ref()?;
        Some(match *page.kb.rows().get(page.kb.row)?.get(page.kb.col)? {
            Key::Char(c) => TouchKey::Char(c),
            Key::Special(Special::Space) => TouchKey::Space,
            Key::Special(Special::Delete) => TouchKey::Delete,
            Key::Special(Special::Done) => TouchKey::Done,
            Key::Special(_) => return None,
        })
    }

    /// The keys on the lower screen `c` (its type in the panel's millimetres, `type_scale::on_second_display`).
    pub(crate) fn paint_lower_keys(&mut self, c: &mut Canvas, panel: (u32, u32)) {
        let p = pal();
        c.clear(p.void);
        // The gamepad moved: the board shows its layer (the digits for the top row), so its cursor is a key below.
        let pad = self.find.page.as_ref().map(|pg| (pg.kb.row, pg.kb.col));
        if pad != self.lower_keys.pad_seen {
            let first = self.lower_keys.pad_seen.is_none();
            self.lower_keys.pad_seen = pad;
            self.lower_keys.pad_used |= !first;
            if let (false, Some(TouchKey::Char(ch))) = (first, self.lower_keys_pad_key()) {
                self.lower_keys.board.layer = if ch.is_ascii_digit() { Layer::Digits } else { Layer::Letters };
            }
        }
        // A thumb where the panel's millimetres are known: 9 mm high, at least 48 dp wide (`touch_keys::layout`).
        let mm = pocket_ui::type_scale::second_ppi().map(|ppi| ppi / 25.4 * c.w as f32 / panel.0.max(1) as f32);
        let least = mm.map_or(0, |mm| (mm * THUMB_MM).ceil() as i32);
        let board = self.lower_keys.board.clone();
        let qwertz = pocket_ui::i18n::current().qwertz();
        let layout = touch_keys::layout(c.w, c.h, least, &touch_keys::rows(board.layer, board.shift, qwertz));
        if let Some(mm) = mm {
            let narrowest = layout.keys.iter().map(|(_, r)| r.2).min().unwrap_or(0);
            if (narrowest as f32) < mm * DP48_MM {
                eprintln!("lower keys: a key is {narrowest} px wide, under 48 dp ({:.0} px)", mm * DP48_MM);
            }
        }
        self.paint_lower_keys_line(c, layout.preview, layout.key.0);
        let pad_key = self.lower_keys_pad_key().filter(|_| self.lower_keys.pad_used);
        let retro = pocket_ui::retro::on();
        let (key_h, _) = layout.key;
        let char_px = self.lower_keys_px(&CHAR_PX, key_h * 9 / 20);
        let word_px = self.lower_keys_px(&WORD_PX, key_h * 3 / 10);
        for (i, (key, (x, y, w, h))) in layout.keys.iter().copied().enumerate() {
            let pressed = board.pressed == Some(i);
            let at_pad = !pressed && board.pressed.is_none() && pad_key.is_some_and(|k| same_key(k, key));
            let lit = key == TouchKey::Shift && board.shift;
            let (fill, ink) = if pressed || at_pad {
                (p.label, p.ink)
            } else if key == TouchKey::Done || lit {
                (p.select, p.ink)
            } else if matches!(key, TouchKey::Char(_) | TouchKey::Space) {
                (p.spine, p.chalk)
            } else {
                (p.pill, p.chalk)
            };
            let r = (h / 7).max(6);
            if pressed || at_pad {
                // A ring around the key under the finger or the gamepad: told apart from Done's fill.
                let ring = ring_of(c.w, h);
                if retro {
                    pocket_ui::retro::plain_bar(c, x - ring, y - ring, w + 2 * ring, h + 2 * ring, p.label);
                    pocket_ui::retro::plain_bar(c, x, y, w, h, p.void);
                } else {
                    c.round_rect(x - ring, y - ring, w + 2 * ring, h + 2 * ring, r + ring, p.label);
                    c.round_rect(x, y, w, h, r, p.void);
                }
            }
            let inset = if pressed || at_pad { ring_of(c.w, h) } else { 0 };
            if retro {
                pocket_ui::retro::plain_bar(c, x + inset, y + inset, w - 2 * inset, h - 2 * inset, fill);
            } else {
                c.round_rect(x + inset, y + inset, w - 2 * inset, h - 2 * inset, (r - inset).max(4), fill);
            }
            // The player's keys are no words to translate: a letter, `123`, `ABC`. Shift, Space, Delete, Clear and Done are.
            let (label, face, px, translate) = match key {
                TouchKey::Char(ch) => (ch.to_string(), Face::Title, char_px, false),
                TouchKey::Layer => ((if board.layer == Layer::Letters { "123" } else { "ABC" }).to_string(), Face::Body, word_px, false),
                TouchKey::Shift => ("Shift".to_string(), Face::Body, word_px, true),
                TouchKey::Space => ("Space".to_string(), Face::Body, word_px, true),
                TouchKey::Delete => ("Delete".to_string(), Face::Body, word_px, true),
                TouchKey::Clear => ("Clear".to_string(), Face::Body, word_px, true),
                TouchKey::Done => ("Done".to_string(), Face::Body, word_px, true),
            };
            let was = self.text.translating();
            self.text.set_translate(translate && was);
            // The largest size that stands in the key's height and its width (a long word in German is set smaller, not cut).
            let sizes: Vec<u32> = if face == Face::Body { WORD_PX.iter().copied().filter(|s| *s <= px).collect() } else { vec![px] };
            let (px, word) = self.text.fit_sizes(face, &sizes, &label, w - w / 8);
            let lw = self.text.width(face, px, &word);
            let shown_px = pocket_ui::type_scale::px(px) as i32;
            self.text.draw(c, face, px, x + (w - lw) / 2, y + (h + shown_px * 7 / 10) / 2, ink, &word);
            self.text.set_translate(was);
            if let Some(name) = mark_name(key) {
                pocket_ui::shares::mark(name, x, y, w, h);
            }
        }
        pocket_ui::shares::mark("lower-keys", layout.preview.0, layout.preview.1 + layout.preview.3, layout.preview.2, c.h - layout.preview.1 - layout.preview.3);
        self.lower_keys.layout = Some(layout);
    }

    /// The largest of `sizes` whose letters stand no taller than `room` on this screen.
    fn lower_keys_px(&self, sizes: &[u32], room: i32) -> u32 {
        sizes.iter().copied().find(|px| pocket_ui::type_scale::px(*px) as i32 <= room).unwrap_or(*sizes.last().unwrap_or(&20))
    }

    /// Over the keys: what is typed, in a field as the search's above (its end where it is long, the last time's query
    /// marked, the caret after it), and what it found.
    fn paint_lower_keys_line(&mut self, c: &mut Canvas, (x, y, w, h): touch_keys::Rect, key_h: i32) {
        let Some(page) = self.find.page.take() else { return };
        let p = pal();
        let head_px = 28;
        let head = pocket_ui::type_scale::px(head_px) as i32;
        // The field: as high as a key, at the foot of the room, the heading over it where there is room.
        let fh = key_h.min(h).max(1);
        let fy = y + h - fh;
        let title = if page.can_widen() && page.all_romm { "Search all RomM games" } else { "Search" };
        if fy - y >= head * 2 {
            self.text.draw(c, Face::Body, head_px, x + 4, fy - head * 3 / 5, p.dust, title);
        }
        c.rect(x, fy, w, fh, p.label);
        let count = super::app_search::search_count(&page);
        let count_w = if count.is_empty() { 0 } else { self.text.width(Face::Body, 28, &count) + 28 };
        let pad = (fh / 5).clamp(12, 32);
        let room = w - 2 * pad - count_w;
        let text_px = self.lower_keys_px(&[50, 44, 37], fh * 9 / 20);
        let shown_px = pocket_ui::type_scale::px(text_px) as i32;
        let base = fy + (fh + shown_px * 7 / 10) / 2;
        if !count.is_empty() {
            self.text.draw_right(c, Face::Body, 28, x + w - pad, base, p.label_dust, &count);
        }
        let caret_h = (shown_px * 6 / 5).min(fh - 8);
        let caret_y = fy + (fh - caret_h) / 2;
        if page.kb.text.is_empty() {
            let hint = self.text.fit(Face::Title, text_px, "Any game, by its name", room - 16);
            self.text.draw(c, Face::Title, text_px, x + pad + 16, base, p.label_dust, &hint);
            c.rect(x + pad, caret_y, 4, caret_h, p.ink);
        } else {
            let was = self.text.translating();
            self.text.set_translate(false);
            let shown = super::app_search::tail_fit_at(&mut self.text, text_px, &page.kb.text, room);
            if page.kept {
                let mw = self.text.width(Face::Title, text_px, &shown);
                c.rect(x + pad - 8, caret_y, mw + 16, caret_h, pocket_ui::gfx::mix(p.label, p.ink, 56));
            }
            let tw = self.text.draw(c, Face::Title, text_px, x + pad, base, p.ink, &shown);
            self.text.set_translate(was);
            if !page.kept {
                c.rect(x + pad + tw + 4, caret_y, 4, caret_h, p.ink);
            }
        }
        pocket_ui::shares::mark("lower-keys-line", x, fy, w, fh);
        self.find.page = Some(page);
    }

    /// `--snapshot second:keys[:<system>:<name>][:<moves>]`: the lower screen while the search is typed above, its keys
    /// played through the same touch path as a finger. Moves (comma separated): `type=<text>` taps the keys of the text
    /// (switching to `123` and back for a digit, Shift for a capital), `tap=<key>` one key (`shift`, `123`, `space`,
    /// `delete`, `clear`, `done` or a letter), `slide=<a>-<b>` down on one key and lifted on another, `cancel=<key>` a
    /// touch Android took back, `pad=<button>` a gamepad button on the search (`up`, `down`, `left`, `right`, `a`, `b`,
    /// `start`, `select`, `r2`), `kept=<query>` the search opened again with the last time's query. Without `<system>:<name>` the shelf
    /// rests on no game. Painted after the moves as the screen is then: the keys, or the lower screen's own view again
    /// once they went.
    pub(crate) fn lower_keys_snapshot(&mut self, item: Option<super::Item>, moves: &str, c: &mut Canvas) {
        use super::app_console_deck::Scene;
        let kept = moves.split(',').find_map(|m| m.strip_prefix("kept="));
        let state = match kept {
            Some(q) => format!("search:kept:{q}"),
            None => "search:fresh".to_string(),
        };
        self.find_snapshot(&state);
        self.lower_keys.forced = true;
        let panel = (c.w.max(1) as u32, c.h.max(1) as u32);
        let mut deck = Some(self.make_deck(item));
        let paint = |app: &mut App, c: &mut Canvas, deck: &mut Option<super::app_console_deck::Deck>| {
            for _ in 0..2 {
                // Each frame on its own: the text record holds the last one only (`text::boxes`).
                pocket_ui::text::boxes::reset();
                app.paint_in_appearance(c, &mut |app, c| app.paint_second(c, deck, Scene::Rest, panel));
            }
        };
        paint(self, c, &mut deck);
        let centre = |app: &App, key: TouchKey| -> Option<(f32, f32)> {
            let l = app.lower_keys.layout.as_ref()?;
            l.keys.iter().find(|(k, _)| same_key(*k, key)).map(|(_, (x, y, w, h))| ((x + w / 2) as f32, (y + h / 2) as f32))
        };
        let tap = |app: &mut App, c: &mut Canvas, deck: &mut Option<super::app_console_deck::Deck>, key: TouchKey| {
            if let Some(at) = centre(app, key) {
                app.lower_keys_touch(Phase::Down, at);
                app.lower_keys_touch(Phase::Up, at);
            } else {
                println!("lower keys: no key {key:?} below");
            }
            app.lower_keys_tick();
            paint(app, c, deck);
        };
        let key_of = |word: &str| -> Option<TouchKey> {
            Some(match word {
                "shift" => TouchKey::Shift,
                "123" | "abc" => TouchKey::Layer,
                "space" => TouchKey::Space,
                "delete" => TouchKey::Delete,
                "clear" => TouchKey::Clear,
                "done" => TouchKey::Done,
                w if w.chars().count() == 1 => TouchKey::Char(w.chars().next()?),
                _ => return None,
            })
        };
        for m in moves.split(',').filter(|m| !m.is_empty()) {
            let (what, arg) = m.split_once('=').unwrap_or((m, ""));
            match what {
                "type" => {
                    for ch in arg.chars() {
                        let digit = !ch.is_ascii_alphabetic() && ch != ' ';
                        if digit != (self.lower_keys.board.layer == Layer::Digits) {
                            tap(self, c, &mut deck, TouchKey::Layer);
                        }
                        if ch.is_ascii_uppercase() && !self.lower_keys.board.shift {
                            tap(self, c, &mut deck, TouchKey::Shift);
                        }
                        tap(self, c, &mut deck, if ch == ' ' { TouchKey::Space } else { TouchKey::Char(ch) });
                    }
                }
                "tap" => match key_of(arg) {
                    Some(k) => tap(self, c, &mut deck, k),
                    None => println!("lower keys: no key {arg}"),
                },
                "slide" | "cancel" => {
                    let (a, b) = arg.split_once('-').unwrap_or((arg, arg));
                    let (Some(from), Some(to)) = (key_of(a).and_then(|k| centre(self, k)), key_of(b).and_then(|k| centre(self, k))) else { continue };
                    self.lower_keys_touch(Phase::Down, from);
                    self.lower_keys_touch(Phase::Move, ((from.0 + to.0) / 2.0, (from.1 + to.1) / 2.0));
                    self.lower_keys_touch(Phase::Move, to);
                    if what == "cancel" {
                        // Painted with the finger still down and taken back: no key may stay pressed after it.
                        paint(self, c, &mut deck);
                        self.lower_keys_cancel();
                        println!("lower keys: cancelled, pressed {:?}", self.lower_keys.board.pressed);
                        // A lift after the cancel (Android sends none, a stale one must still type nothing).
                        self.lower_keys_touch(Phase::Up, to);
                    } else {
                        self.lower_keys_touch(Phase::Up, to);
                    }
                    self.lower_keys_tick();
                    paint(self, c, &mut deck);
                }
                "pad" => {
                    let b = match arg {
                        "up" => pocket_ui::pad::Button::Up,
                        "down" => pocket_ui::pad::Button::Down,
                        "left" => pocket_ui::pad::Button::Left,
                        "right" => pocket_ui::pad::Button::Right,
                        "a" => super::CONFIRM,
                        "b" => super::CANCEL,
                        "start" => pocket_ui::pad::Button::Start,
                        "select" => pocket_ui::pad::Button::Select,
                        "r2" => pocket_ui::pad::Button::R2,
                        _ => continue,
                    };
                    self.search_input(b);
                    self.lower_keys_tick();
                    paint(self, c, &mut deck);
                }
                _ => {}
            }
        }
        self.lower_keys_tick();
        paint(self, c, &mut deck);
        let page = self.find.page.as_ref();
        println!(
            "lower keys: text {:?} games {} focus {:?} open {} below {} layer {:?} shift {} pressed {:?}",
            page.map(|p| p.kb.text.as_str()).unwrap_or_default(),
            page.map_or(0, |p| p.hits.len()),
            page.map(|p| p.focus),
            page.is_some(),
            self.lower_keys_on(),
            self.lower_keys.board.layer,
            self.lower_keys.board.shift,
            self.lower_keys.board.pressed,
        );
    }
}

/// The ring around a key under the finger: within the gap to the next key (`touch_keys::layout`'s `w / 160`).
fn ring_of(w: i32, key_h: i32) -> i32 {
    (key_h / 24).clamp(2, ((w / 160).max(4) - 1).max(2))
}

/// The board's key `a` is the key `b` (a letter in either case: the pad's search keys are lower case, Shift shows capitals).
fn same_key(a: TouchKey, b: TouchKey) -> bool {
    match (a, b) {
        (TouchKey::Char(x), TouchKey::Char(y)) => x.eq_ignore_ascii_case(&y),
        _ => a == b,
    }
}

/// The share names of the wide keys (`POCKETUI_SHARES`, tests).
fn mark_name(key: TouchKey) -> Option<&'static str> {
    Some(match key {
        TouchKey::Shift => "lower-key-shift",
        TouchKey::Layer => "lower-key-layer",
        TouchKey::Space => "lower-key-space",
        TouchKey::Delete => "lower-key-delete",
        TouchKey::Clear => "lower-key-clear",
        TouchKey::Done => "lower-key-done",
        TouchKey::Char('q' | 'Q') => "lower-key-q",
        TouchKey::Char('1') => "lower-key-1",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upper_keyboard_stays_visible_when_lower_surface_is_missing() {
        assert!(!lower_keys_below_with(false, true, true, Some(false)), "surface loss must keep upper keyboard visible");
        assert!(lower_keys_below_with(false, true, true, Some(true)), "live lower surface moves keys below");
        assert!(lower_keys_below_with(false, true, true, None), "Linux window with no Android surface check moves keys below");
        assert!(!lower_keys_below_with(false, false, true, Some(true)), "dimmed or busy lower display keeps upper keyboard");
        assert!(!lower_keys_below_with(false, true, false, Some(true)), "non-touch external monitor keeps upper keyboard");
        assert!(lower_keys_below_with(true, false, false, Some(false)), "forced snapshot mode still places keys below");
    }
}
