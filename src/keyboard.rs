//! On-screen keyboard for the gamepad: a key grid moved with the D-pad.
//! A types, B deletes (or cancels when empty), Y shift, X symbols, START done.
//!
//! `Keyboard::for_search` is the shorter layout of the game search (`search_page`): letters and digits only,
//! no Shift and no symbols (the search ignores case and punctuation), so X and Y stay free for the results.

use crate::pad::Button;
use crate::touch::{Area, HitMap};

/// Room `setup::paint_keyboard_noted` keeps under the keys for its note on a screen of fewer than 900 lines.
const NOTE_ROOM: i32 = 40;

const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm_.@"];
const SYMBOLS: [&str; 4] = ["!@#$%^&*()", "-_=+[]{}|\\", ";:'\",.<>/?", "`~"];
/// The game search's layout: what a game's name can be found by.
const SEARCH: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"];
/// The same with the German thumb's y and z (the search folds accents, so umlaut keys are not needed).
const SEARCH_DE: [&str; 4] = ["1234567890", "qwertzuiop", "asdfghjkl", "yxcvbnm"];
pub const SEARCH_SPECIALS: [Special; 3] = [Special::Space, Special::Delete, Special::Done];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Special {
    Shift,
    Symbols,
    Space,
    Delete,
    Done,
}

pub const SPECIALS: [Special; 5] = [Special::Shift, Special::Symbols, Special::Space, Special::Delete, Special::Done];

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Editing,
    Done(String),
    Cancelled,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Key {
    Char(char),
    Special(Special),
}

pub struct Keyboard {
    pub text: String,
    pub row: usize,
    pub col: usize,
    pub shift: bool,
    pub symbols: bool,
    /// The game search's layout (`for_search`).
    pub search: bool,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self { text: String::new(), row: 1, col: 0, shift: false, symbols: false, search: false }
    }
}

impl Keyboard {
    /// The game search's keyboard: letters and digits, Space, Delete and Done; it starts on "q".
    pub fn for_search() -> Self {
        Self { search: true, ..Default::default() }
    }

    /// Rows of keys as currently shown; the last row holds the special keys.
    pub fn rows(&self) -> Vec<Vec<Key>> {
        if self.search {
            let layout = if crate::i18n::current().qwertz() { SEARCH_DE } else { SEARCH };
            let mut rows: Vec<Vec<Key>> = layout.iter().map(|r| r.chars().map(Key::Char).collect()).collect();
            rows.push(SEARCH_SPECIALS.iter().map(|s| Key::Special(*s)).collect());
            return rows;
        }
        let layer = if self.symbols { SYMBOLS } else { LETTERS };
        let mut rows: Vec<Vec<Key>> = layer
            .iter()
            .map(|r| {
                r.chars()
                    .map(|c| Key::Char(if self.shift && !self.symbols { c.to_ascii_uppercase() } else { c }))
                    .collect()
            })
            .collect();
        rows.push(SPECIALS.iter().map(|s| Key::Special(*s)).collect());
        rows
    }

    pub fn press(&mut self, b: Button) -> Outcome {
        let rows = self.rows();
        match b {
            Button::Up => {
                let from = self.row;
                self.row = (self.row + rows.len() - 1) % rows.len();
                self.land(&rows, from);
            }
            Button::Down => {
                let from = self.row;
                self.row = (self.row + 1) % rows.len();
                self.land(&rows, from);
            }
            Button::Left => self.col = (self.col + rows[self.row].len() - 1) % rows[self.row].len(),
            Button::Right => self.col = (self.col + 1) % rows[self.row].len(),
            Button::East => return self.activate(rows[self.row][self.col]),
            Button::South => {
                if self.text.pop().is_none() {
                    return Outcome::Cancelled;
                }
            }
            // The search layout has no Shift or symbols: X and Y belong to its results.
            Button::North | Button::West if self.search => {}
            Button::North => self.shift = !self.shift,
            Button::West => {
                self.symbols = !self.symbols;
                self.clamp(&self.rows());
            }
            Button::Start => return Outcome::Done(self.text.clone()),
            _ => {}
        }
        Outcome::Editing
    }

    fn activate(&mut self, key: Key) -> Outcome {
        match key {
            Key::Char(c) => {
                self.text.push(c);
                // Shift is one-shot, as on a phone keyboard.
                self.shift = false;
            }
            Key::Special(Special::Shift) => self.shift = !self.shift,
            Key::Special(Special::Symbols) => {
                self.symbols = !self.symbols;
                self.clamp(&self.rows());
            }
            Key::Special(Special::Space) => self.text.push(' '),
            Key::Special(Special::Delete) => {
                self.text.pop();
            }
            Key::Special(Special::Done) => return Outcome::Done(self.text.clone()),
        }
        Outcome::Editing
    }

    /// After Up or Down from row `from`: the search keyboard keeps the column the way it is drawn (the key nearest to
    /// where the cursor was, by x: rows differ in length and the last has wide keys, `search_centres`); the other
    /// layout clamps.
    fn land(&mut self, rows: &[Vec<Key>], from: usize) {
        if !self.search {
            return self.clamp(rows);
        }
        let x = search_centres(&rows[from])[self.col.min(rows[from].len() - 1)];
        let to = search_centres(&rows[self.row]);
        self.col = (0..to.len()).min_by(|&a, &b| (to[a] - x).abs().total_cmp(&(to[b] - x).abs())).unwrap_or(0);
    }

    fn clamp(&mut self, rows: &[Vec<Key>]) {
        self.col = self.col.min(rows[self.row].len() - 1);
    }

    /// The cursor on the key a finger touched; false when this keyboard has no such key.
    pub fn point(&mut self, row: usize, col: usize) -> bool {
        let there = self.rows().get(row).is_some_and(|r| col < r.len());
        if there {
            (self.row, self.col) = (row, col);
        }
        there
    }
}

/// Where the keys of `setup`'s full-page keyboard stand on a `w` by `h` screen: area, row and column. `noted`: painted with a
/// note under it (`setup::paint_keyboard_noted`), else `setup::paint_keyboard_with`. The test below holds every area against
/// the key as it is painted.
pub fn key_areas(kb: &Keyboard, (w, h): (i32, i32), noted: bool) -> Vec<(Area, usize, usize)> {
    let width = w - 2 * crate::palette::MARGIN;
    let reserve = if noted && h < 900 { NOTE_ROOM } else { 0 };
    let (gap, top) = (10, if h < 768 { 268 } else { 290 });
    let key_h = ((crate::kit::content_bottom(h) - reserve - top - 4 * gap) / 5).clamp(48, crate::type_scale::keyboard_key(82, w, h));
    let mut out = Vec::new();
    for (r, row) in kb.rows().iter().enumerate() {
        let widths: Vec<i32> = if r == 4 { [170, 170, 380, 170, 170].iter().map(|k| (width - gap * 4) * k / 1060).collect() } else { vec![(width - gap * 9) / 10; row.len()] };
        let mut x = (w - widths.iter().sum::<i32>() - gap * (widths.len() as i32 - 1)) / 2;
        for (col, key_w) in widths.iter().enumerate().take(row.len()) {
            out.push((Area::new(x, top + r as i32 * (key_h + gap), *key_w, key_h), r, col));
            x += key_w + gap;
        }
    }
    out
}

/// Makes the keys of the keyboard just painted touchable ([`key_areas`]); the page's hints are its own to register.
pub fn register_touch(hits: &mut HitMap, kb: &Keyboard, screen: (i32, i32), noted: bool) {
    for (area, row, col) in key_areas(kb, screen, noted) {
        hits.key(area, row, col);
    }
}

/// The x of every key's middle in a search keyboard row, in key pitches from the row's middle: the rows are drawn
/// centred (`app_search::paint_search_keys`), a letter is 1 wide, Delete and Done 2, Space 4.
fn search_centres(row: &[Key]) -> Vec<f32> {
    let widths: Vec<f32> = row
        .iter()
        .map(|k| match k {
            Key::Special(Special::Space) => 4.0,
            Key::Special(_) => 2.0,
            Key::Char(_) => 1.0,
        })
        .collect();
    let mut x = -widths.iter().sum::<f32>() / 2.0;
    widths
        .iter()
        .map(|w| {
            let c = x + w / 2.0;
            x += w;
            c
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_shifts_deletes_and_finishes() {
        let mut kb = Keyboard::default();
        // Row 1 starts at 'q'; shift, type, move right, type.
        kb.press(Button::North);
        kb.press(Button::East);
        kb.press(Button::Right);
        kb.press(Button::East);
        assert_eq!(kb.text, "Qw", "shift only applies to one letter");
        kb.press(Button::South);
        assert_eq!(kb.text, "Q");
        assert_eq!(kb.press(Button::Start), Outcome::Done("Q".into()));
    }

    #[test]
    fn delete_on_empty_cancels_and_rows_wrap() {
        let mut kb = Keyboard::default();
        assert_eq!(kb.press(Button::South), Outcome::Cancelled);
        kb.row = 0;
        kb.col = 9;
        kb.press(Button::Up);
        assert_eq!(kb.row, 4);
        assert_eq!(kb.col, 4, "clamped to the special row");
    }

    #[test]
    fn the_search_layout_has_letters_digits_and_three_specials_and_leaves_x_and_y_alone() {
        let mut kb = Keyboard::for_search();
        let rows = kb.rows();
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[4], SEARCH_SPECIALS.iter().map(|s| Key::Special(*s)).collect::<Vec<_>>());
        assert_eq!((kb.row, kb.col), (1, 0), "starts on q");
        kb.press(Button::North);
        kb.press(Button::West);
        assert!(!kb.shift && !kb.symbols);
        kb.press(Button::East);
        assert_eq!(kb.text, "q", "never upper case");
        // Row 1 (10 keys) to row 2 (9 keys) from the last column: the nearest key, the last one.
        kb.col = 9;
        kb.press(Button::Down);
        assert_eq!((kb.row, kb.col), (2, 8));
        kb.row = 4;
        kb.col = 2;
        assert_eq!(kb.press(Button::East), Outcome::Done("q".into()), "the last special is Done");
    }

    #[test]
    fn up_and_down_on_the_search_keyboard_keep_the_column_as_drawn() {
        let mut kb = Keyboard::for_search();
        // Rows of 9 and 10 keys are both centred: "g", the middle of its row, is between "t" and "y" (a tie goes left).
        let at = |kb: &Keyboard| match kb.rows()[kb.row][kb.col] {
            Key::Char(c) => c.to_string(),
            Key::Special(s) => format!("{s:?}"),
        };
        kb.row = 2;
        kb.col = 4; // g, the middle of its row
        kb.press(Button::Up);
        assert_eq!(at(&kb), "t");
        // Down to the bottom letters and on to the special row: Space is at 4 wide, Delete and Done 2 each.
        kb.row = 3;
        kb.col = 6; // m, the right end of the row
        kb.press(Button::Down);
        assert_eq!(at(&kb), "Done", "m is the row's right end, above Done, not column 6 clamped to the last of three");
        kb.row = 3;
        kb.col = 0; // z, far left
        kb.press(Button::Down);
        assert_eq!(at(&kb), "Space");
        // Wrapping from the digits to the specials and back keeps the side.
        kb.row = 0;
        kb.col = 9;
        kb.press(Button::Up);
        assert_eq!(at(&kb), "Done");
        kb.press(Button::Up);
        assert_eq!(at(&kb), "m", "Done is at the right: the letter above it is m, not the third key of the row");
    }

    /// Every touch area is the key as `setup` paints it: with the cursor moved from one key to another, exactly those two
    /// change, and the area of the key covers what changed.
    #[test]
    fn every_key_s_touch_area_is_the_key_on_the_screen() {
        use crate::gfx::Canvas;
        for (w, h) in [(1920, 1080), (1240, 1080), (1440, 1440), (1024, 768), (1280, 720), (1280, 960)] {
            for noted in [false, true] {
                for (search, symbols) in [(false, false), (false, true), (true, false)] {
                    let mut kb = if search { Keyboard::for_search() } else { Keyboard::default() };
                    kb.symbols = symbols;
                    let mut text = crate::text::Text::new();
                    let mut paint = |kb: &Keyboard| {
                        let mut buf = vec![0u32; (w * h) as usize];
                        let mut c = Canvas::new(&mut buf, w as u32, h as u32);
                        if noted {
                            crate::setup::paint_keyboard_noted(&mut c, &mut text, kb, "Done", "A note");
                        } else {
                            crate::setup::paint_keyboard_with(&mut c, &mut text, kb, "Done");
                        }
                        buf
                    };
                    let areas = key_areas(&kb, (w, h), noted);
                    assert_eq!(areas.len(), kb.rows().iter().map(Vec::len).sum::<usize>());
                    assert!(kb.point(0, 0) && !kb.point(9, 0) && !kb.point(0, 99));
                    let base = paint(&kb);
                    let home = areas[0].0;
                    for &(a, row, col) in areas.iter().skip(1).step_by(7).chain(areas.last()) {
                        assert!(kb.point(row, col));
                        let now = paint(&kb);
                        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
                        for (i, _) in now.iter().zip(&base).enumerate().filter(|(_, (a, b))| a != b) {
                            let (x, y) = (i as i32 % w, i as i32 / w);
                            if !home.contains(x as f32, y as f32) {
                                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                            }
                        }
                        assert_eq!(Area::new(x0, y0, x1 - x0, y1 - y0), a, "{w}x{h} noted {noted} search {search}: key {row}/{col}");
                    }
                }
            }
        }
    }
}
