//! The touch keyboard on a two-screen handheld's lower touch screen (docs/DUAL-SCREEN.md): while the game search is
//! typed above, the keys are below, large enough for a thumb, and the search's list above keeps the whole screen.
//!
//! This file is what the keyboard is without painting it: its rows (letters, or digits and signs behind `123`), where
//! every key lies on a screen of a given size, and what a finger does on it. A key acts on the lift, where the finger is
//! then (sliding to the next key types that one), so a finger that lands between keys can still be moved onto one. A
//! touch taken back (Android's ACTION_CANCEL) types nothing. Shift is one shot, as on a phone. `app_lower_keys` paints it
//! and hands what was typed to the search.

use crate::touch::Phase;

/// What a key types or does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TouchKey {
    Char(char),
    Shift,
    /// `123` on the letters, `ABC` on the digits.
    Layer,
    Space,
    Delete,
    Clear,
    Done,
}

/// The letters, or the digits and signs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    #[default]
    Letters,
    Digits,
}

/// What a key did to the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    Char(char),
    Delete,
    Clear,
    Done,
}

const LETTERS: [&str; 3] = ["qwertyuiop", "asdfghjkl", "zxcvbnm"];
/// The German thumb's y and z (as the search's gamepad keyboard, `keyboard::SEARCH_DE`).
const LETTERS_DE: [&str; 3] = ["qwertzuiop", "asdfghjkl", "yxcvbnm"];
const DIGITS: [&str; 3] = ["1234567890", "-/:;()&@!?", ".,'\"+=#%"];

/// A rectangle in the canvas's units: x, y, w, h.
pub type Rect = (i32, i32, i32, i32);

/// The keyboard on a screen: the line that shows what is typed, and every key.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub preview: Rect,
    pub keys: Vec<(TouchKey, Rect)>,
    /// The keys' height, and a letter key's width.
    pub key: (i32, i32),
}

/// The rows of `layer` (`shift`: the letters upper case; `qwertz`: the German layout) with every key's width in tenths of
/// a letter key: four rows, the last two with the wide keys.
pub fn rows(layer: Layer, shift: bool, qwertz: bool) -> Vec<Vec<(TouchKey, i32)>> {
    let chars = |s: &str| -> Vec<(TouchKey, i32)> {
        s.chars().map(|c| (TouchKey::Char(if shift && layer == Layer::Letters { c.to_ascii_uppercase() } else { c }), 10)).collect()
    };
    let src = match layer {
        Layer::Letters if qwertz => LETTERS_DE,
        Layer::Letters => LETTERS,
        Layer::Digits => DIGITS,
    };
    let mut third = chars(src[2]);
    match layer {
        // Shift and Delete at the ends of the third row, as on a phone.
        Layer::Letters => {
            third.insert(0, (TouchKey::Shift, 15));
            third.push((TouchKey::Delete, 15));
        }
        // No Shift for digits: the signs take its room, Delete stays where it is.
        Layer::Digits => third.push((TouchKey::Delete, 20)),
    }
    vec![
        chars(src[0]),
        chars(src[1]),
        third,
        vec![(TouchKey::Layer, 15), (TouchKey::Space, 40), (TouchKey::Clear, 20), (TouchKey::Done, 25)],
    ]
}

/// Where the keys of `rows` lie on a `w` x `h` screen. `least` is the least a key may be in either direction (a thumb's
/// size where the panel's millimetres are known, 48 dp): the keys are a little taller than wide, as large as the width allows and
/// at least `least` high; they stand at the bottom and the line of what is typed takes the room above them.
pub fn layout(w: i32, h: i32, least: i32, rows: &[Vec<(TouchKey, i32)>]) -> Layout {
    let (w, h) = (w.max(1), h.max(1));
    let margin = (w / 64).max(6);
    let gap = (w / 160).max(4);
    // A letter key: ten in the first row and the gaps between.
    let unit = ((w - 2 * margin - 9 * gap) / 10).max(1);
    let n = rows.len().max(1) as i32;
    // A little taller than wide (a thumb lands longer than wide), at least `least`; but never so tall that the line above
    // has less than a fifth of the screen.
    let room = h - 2 * margin - (n - 1) * gap - h / 5;
    let key_h = (unit * 13 / 10).max(least).min(room / n).max(1);
    let total = 10 * unit + 9 * gap;
    let left = (w - total) / 2;
    let top = h - margin - n * key_h - (n - 1) * gap;
    let mut keys = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let y = top + r as i32 * (key_h + gap);
        let tenths: i32 = row.iter().map(|(_, t)| t).sum();
        // The row's keys in their tenths; the gaps are as wide everywhere; a row of wide keys spreads over the whole width,
        // a row of letters only (the second, nine letters) stands in the middle at the letters' own pitch.
        let gaps = (row.len() as i32 - 1) * gap;
        let wide = row.iter().any(|(_, t)| *t != 10);
        let span = if wide { total - gaps } else { unit * tenths / 10 };
        let mut x = if wide { left } else { (w - span - gaps) / 2 };
        let mut used = 0;
        for (i, (key, t)) in row.iter().enumerate() {
            // The last key ends at the row's end exactly (no pixel lost to rounding).
            let kw = if i + 1 == row.len() { span - used } else { span * t / tenths };
            keys.push((*key, (x, y, kw, key_h)));
            used += kw;
            x += kw + gap;
        }
    }
    let preview = (left, margin, total, (top - gap - margin).max(1));
    Layout { preview, keys, key: (key_h, unit) }
}

/// The keyboard's state: its layer and Shift, and the key under a finger now.
#[derive(Clone, Debug, Default)]
pub struct Board {
    pub layer: Layer,
    pub shift: bool,
    /// The key under the finger (an index into the layout's keys), shown pressed.
    pub pressed: Option<usize>,
    /// A finger came down on the keyboard and is not lifted or taken back.
    down: bool,
}

impl Board {
    /// The key at `(x, y)`, or None between keys and off them.
    pub fn key_at(layout: &Layout, x: f32, y: f32) -> Option<usize> {
        layout.keys.iter().position(|(_, (kx, ky, kw, kh))| x >= *kx as f32 && x < (kx + kw) as f32 && y >= *ky as f32 && y < (ky + kh) as f32)
    }

    /// A finger on the keyboard laid out as `layout`: down and moving show the key under it, the lift acts on the key
    /// where it is lifted. Shift and `123` change the keyboard (None); a letter, a digit or Space type, Delete, Clear and
    /// Done are edits of the text.
    pub fn touch(&mut self, layout: &Layout, phase: Phase, (x, y): (f32, f32)) -> Option<Edit> {
        match phase {
            Phase::Down => {
                self.down = true;
                self.pressed = Self::key_at(layout, x, y);
                None
            }
            Phase::Move => {
                if self.down {
                    self.pressed = Self::key_at(layout, x, y);
                }
                None
            }
            Phase::Up => {
                let was_down = std::mem::take(&mut self.down);
                self.pressed = None;
                let key = Self::key_at(layout, x, y).filter(|_| was_down)?;
                self.press(layout.keys[key].0)
            }
        }
    }

    /// The touch was taken back: nothing typed, no key left pressed.
    pub fn cancel(&mut self) {
        self.down = false;
        self.pressed = None;
    }

    /// `key` pressed.
    pub fn press(&mut self, key: TouchKey) -> Option<Edit> {
        match key {
            TouchKey::Char(c) => {
                self.shift = false;
                Some(Edit::Char(c))
            }
            TouchKey::Space => Some(Edit::Char(' ')),
            TouchKey::Shift => {
                self.shift = !self.shift;
                None
            }
            TouchKey::Layer => {
                self.layer = if self.layer == Layer::Letters { Layer::Digits } else { Layer::Letters };
                self.shift = false;
                None
            }
            TouchKey::Delete => Some(Edit::Delete),
            TouchKey::Clear => Some(Edit::Clear),
            TouchKey::Done => Some(Edit::Done),
        }
    }

    /// Back to the letters, no Shift, nothing pressed: the keyboard as it opens.
    pub fn reset(&mut self) {
        *self = Board::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn letters() -> Vec<Vec<(TouchKey, i32)>> {
        rows(Layer::Letters, false, false)
    }

    fn centre(l: &Layout, key: TouchKey) -> (f32, f32) {
        let (_, (x, y, w, h)) = l.keys.iter().find(|(k, _)| *k == key).unwrap_or_else(|| panic!("{key:?}"));
        ((x + w / 2) as f32, (y + h / 2) as f32)
    }

    fn tap(b: &mut Board, l: &Layout, key: TouchKey) -> Option<Edit> {
        let p = centre(l, key);
        b.touch(l, Phase::Down, p);
        b.touch(l, Phase::Up, p)
    }

    #[test]
    fn every_key_is_inside_the_screen_apart_from_the_others_and_at_least_a_thumb() {
        for (w, h, least) in [(1280, 960, 108), (1920, 1080, 120), (1024, 768, 85), (640, 480, 53)] {
            for layer in [Layer::Letters, Layer::Digits] {
                let l = layout(w, h, least, &rows(layer, false, false));
                assert_eq!(l.keys.len(), if layer == Layer::Letters { 32 } else { 33 });
                for (i, (k, (x, y, kw, kh))) in l.keys.iter().enumerate() {
                    assert!(*x >= 0 && *y >= 0 && x + kw <= w && y + kh <= h, "{w}x{h} {k:?} off the screen");
                    assert!(*kw >= least && *kh >= least, "{w}x{h} {k:?} {kw}x{kh} under {least}");
                    assert!(*y >= l.preview.1 + l.preview.3, "{w}x{h} {k:?} under the line");
                    for (k2, (x2, y2, w2, h2)) in &l.keys[i + 1..] {
                        let apart = x + kw <= *x2 || x2 + w2 <= *x || y + kh <= *y2 || y2 + h2 <= *y;
                        assert!(apart, "{w}x{h} {k:?} over {k2:?}");
                    }
                }
                assert!(l.preview.3 >= h / 6, "{w}x{h}: the line of what is typed has room {:?}", l.preview);
            }
        }
    }

    #[test]
    fn taps_type_shift_is_one_shot_and_123_switches_the_layer() {
        let mut b = Board::default();
        let l = layout(1280, 960, 108, &letters());
        assert_eq!(tap(&mut b, &l, TouchKey::Char('m')), Some(Edit::Char('m')));
        assert_eq!(tap(&mut b, &l, TouchKey::Shift), None);
        assert!(b.shift);
        let l = layout(1280, 960, 108, &rows(b.layer, b.shift, false));
        assert_eq!(tap(&mut b, &l, TouchKey::Char('A')), Some(Edit::Char('A')));
        assert!(!b.shift, "Shift types one capital");
        assert_eq!(tap(&mut b, &l, TouchKey::Space), Some(Edit::Char(' ')));
        assert_eq!(tap(&mut b, &l, TouchKey::Delete), Some(Edit::Delete));
        assert_eq!(tap(&mut b, &l, TouchKey::Clear), Some(Edit::Clear));
        assert_eq!(tap(&mut b, &l, TouchKey::Layer), None);
        assert_eq!(b.layer, Layer::Digits);
        let l = layout(1280, 960, 108, &rows(b.layer, b.shift, false));
        assert_eq!(tap(&mut b, &l, TouchKey::Char('6')), Some(Edit::Char('6')));
        assert_eq!(tap(&mut b, &l, TouchKey::Layer), None);
        assert_eq!(b.layer, Layer::Letters);
        assert_eq!(tap(&mut b, &l, TouchKey::Done), Some(Edit::Done));
    }

    #[test]
    fn the_lift_types_the_key_under_the_finger_and_a_cancel_types_nothing() {
        let mut b = Board::default();
        let l = layout(1280, 960, 108, &letters());
        let (q, w) = (centre(&l, TouchKey::Char('q')), centre(&l, TouchKey::Char('w')));
        b.touch(&l, Phase::Down, q);
        assert_eq!(b.pressed.map(|i| l.keys[i].0), Some(TouchKey::Char('q')));
        b.touch(&l, Phase::Move, w);
        assert_eq!(b.pressed.map(|i| l.keys[i].0), Some(TouchKey::Char('w')), "the pressed key follows the finger");
        assert_eq!(b.touch(&l, Phase::Up, w), Some(Edit::Char('w')));
        assert_eq!(b.pressed, None);
        // Taken back: nothing typed, nothing held, and a lift after it is no tap.
        b.touch(&l, Phase::Down, q);
        b.cancel();
        assert_eq!(b.pressed, None);
        assert_eq!(b.touch(&l, Phase::Up, q), None, "a lift after a cancel types nothing");
        // A lift between keys or above them types nothing.
        b.touch(&l, Phase::Down, q);
        assert_eq!(b.touch(&l, Phase::Up, (l.preview.0 as f32 + 4.0, l.preview.1 as f32 + 4.0)), None);
    }

    #[test]
    fn german_has_qwertz_and_the_digits_have_no_shift() {
        let de = rows(Layer::Letters, false, true);
        assert_eq!(de[0][5].0, TouchKey::Char('z'));
        assert_eq!(de[2][1].0, TouchKey::Char('y'));
        let digits = rows(Layer::Digits, true, false);
        assert!(digits.iter().flatten().all(|(k, _)| *k != TouchKey::Shift));
        assert_eq!(digits[0][0].0, TouchKey::Char('1'));
        assert_eq!(rows(Layer::Letters, true, false)[0][0].0, TouchKey::Char('Q'));
    }
}
