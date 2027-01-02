//! What is written over a film: its subtitle, and the bar with the time, the volume and short messages.
//!
//! Both are drawn after the picture's effects and at the screen's own resolution, so a scanline never goes through a letter. Where the
//! film's process draws the picture itself it uses [`Layer`]; on the Brick `pocket-fb` does, and gets the two texts as `sub` and `seek`
//! of `pocket_overlay` (`brick_picture`), with their size.

use super::session::Cue;
use crate::gfx::Canvas;
use crate::overlay::{with_coverage, KEY, PILL};
use crate::text::{Face, Text};
use crate::{retro, type_scale};
use glow::HasContext;

/// The longest text, in bytes of UTF-8.
pub const MAX_TEXT: usize = 600;

/// The two texts; an empty one isn't there.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Texts {
    pub sub: String,
    /// [`Bar::to_wire`].
    pub seek: String,
    /// In the text size Large. They may be painted in another process, which knows no settings. Without a text it is off.
    pub large: bool,
}

impl Texts {
    /// In the text size of this thread.
    pub fn new(sub: String, seek: String) -> Texts {
        let large = type_scale::get() == type_scale::TextSize::Large && !(sub.is_empty() && seek.is_empty());
        Texts { sub, seek, large }
    }
}

/// Paints in this text size, whatever the thread's own is.
fn sized<R>(large: bool, paint: impl FnOnce() -> R) -> R {
    let before = type_scale::get();
    type_scale::set(if large { type_scale::TextSize::Large } else { type_scale::TextSize::Normal });
    let done = paint();
    type_scale::set(before);
    done
}

/// `text` as far as it fits into [`MAX_TEXT`], never through a character.
pub fn cut(text: &str) -> &str {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// What is said at `pos_us`, without empty lines, one speaker under the other.
pub fn subtitle<'a>(cues: impl IntoIterator<Item = &'a Cue>, pos_us: i64) -> String {
    let now = cues.into_iter().filter(|c| c.from_us <= pos_us && pos_us < c.to_us);
    let lines: Vec<&str> = now.flat_map(|c| c.text.lines()).map(str::trim).filter(|l| !l.is_empty()).collect();
    cut(&lines.join("\n")).trim_end().to_string()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    Plays,
    #[default]
    Paused,
    /// On the way to a target.
    Waits,
}

const STATES: [(State, &str); 3] = [(State::Plays, "play"), (State::Paused, "pause"), (State::Waits, "wait")];

/// The bar at the bottom.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bar {
    pub pos_us: i64,
    /// None: the file doesn't say.
    pub dur_us: Option<i64>,
    pub state: State,
    /// 0 to 100, while it changes.
    pub volume: Option<u8>,
    /// A message, in the reader's language.
    pub note: String,
}

impl Bar {
    /// `<seconds>;<length>;<state>;<volume>;<message>`: whole seconds, so that it changes no more often than what is drawn.
    pub fn to_wire(&self) -> String {
        let state = STATES.iter().find(|s| s.0 == self.state).map_or("", |s| s.1);
        let dur = self.dur_us.map_or(String::new(), |d| (d / 1_000_000).to_string());
        let volume = self.volume.map_or(String::new(), |v| v.min(100).to_string());
        cut(&format!("{};{dur};{state};{volume};{}", self.pos_us / 1_000_000, self.note)).to_string()
    }

    pub fn from_wire(wire: &str) -> Option<Bar> {
        let mut parts = wire.splitn(5, ';');
        let mut next = || parts.next();
        let seconds = |s: &str| s.parse::<u32>().ok().map(|s| i64::from(s) * 1_000_000);
        let optional = |s: &str| if s.is_empty() { Some(None) } else { seconds(s).map(Some) };
        let pos_us = seconds(next()?)?;
        let dur_us = optional(next()?)?;
        let state = next().and_then(|s| STATES.iter().find(|x| x.1 == s))?.0;
        let volume = match next()? {
            "" => None,
            v => Some(v.parse::<u8>().ok().filter(|v| *v <= 100)?),
        };
        Some(Bar { pos_us, dur_us, state, volume, note: next()?.to_string() })
    }
}

/// `2:05`, or `1:02:05` for a film of an hour and more.
pub fn time_text(us: i64, long: bool) -> String {
    let s = us.max(0) / 1_000_000;
    if long || s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

const INK: u32 = 0xffffff;
const TRACK: u32 = 0x5a5a5a;
/// How dark the ground under the letters is, of 255; the letters themselves are solid.
const GROUND_ALPHA: u32 = 0xd0;
/// The most lines of a subtitle and of a message.
const SUB_LINES: usize = 4;
const NOTE_LINES: usize = 2;

/// A picture in the screen's own pixels, its coverage in the top byte.
pub struct Raster {
    pub w: i32,
    pub h: i32,
    pub px: Vec<u32>,
}

/// The type's size for this screen: as large as a TV's subtitles, and one that a pixel font has.
fn type_px((view_w, view_h): (u32, u32)) -> u32 {
    let px = (view_h / 18).min(view_w / 22).clamp(20, 96);
    if retro::on() { (px + 4) / 8 * 8 } else { px }
}

fn margin((view_w, view_h): (u32, u32)) -> i32 {
    (view_w.min(view_h) / 30) as i32
}

fn paint(w: i32, h: i32, radius: i32, draw: impl FnOnce(&mut Canvas)) -> Raster {
    let mut buf = vec![KEY; (w * h) as usize];
    let mut c = Canvas::new(&mut buf, w as u32, h as u32);
    if retro::on() {
        c.rect(0, 0, w, h, PILL);
    } else {
        c.round_rect(0, 0, w, h, radius, PILL);
    }
    draw(&mut c);
    let ground = |p: u32| if p == 0xff00_0000 | PILL { GROUND_ALPHA << 24 | PILL } else { p };
    Raster { w, h, px: with_coverage(&buf).into_iter().map(ground).collect() }
}

/// `words` in lines no wider than `max`. They stay as the film has them where they fit. Where one doesn't, what belongs together
/// is broken anew into as few lines as it takes, all about as long: a rest of two words between two long lines is hard to read
/// and hides the film.
fn subtitle_lines(text: &mut Text, words: &str, px: u32, max: i32) -> Vec<String> {
    let given: Vec<&str> = words.lines().collect();
    if given.len() <= SUB_LINES && given.iter().all(|l| text.width(Face::Body, px, l) <= max) {
        return given.into_iter().map(String::from).collect();
    }
    let mut lines = |apart: fn(&str) -> bool| {
        let parts = passages(&given, apart);
        let lines: Vec<String> = parts.iter().flat_map(|p| balanced(text, p, px, max)).collect();
        (parts, lines)
    };
    let sentences = lines(|before| before.trim_end_matches(['"', '\'', '”', '’', '»', ')', ']']).ends_with(['.', '!', '?', '…', '。', '！', '？']));
    let joined = lines(|_| false);
    let (parts, lines) = if joined.1.len() < sentences.1.len() { joined } else { sentences };
    if lines.len() <= SUB_LINES {
        return lines;
    }
    let mut most: Vec<String> = Vec::new();
    for part in parts {
        let room = SUB_LINES - most.len();
        if room > 0 {
            most.extend(text.wrap_prose_at_most(Face::Body, px, &part, max, room));
        }
    }
    most
}

/// Lines that go on in the next one put together. A speaker's dash begins a new passage, and so does a line after one that is
/// `apart` from what follows.
fn passages(given: &[&str], apart: impl Fn(&str) -> bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in given {
        match out.last_mut() {
            Some(last) if !line.starts_with(['-', '–', '—', '‐']) && !apart(last.as_str()) => {
                let glued = last.chars().last().zip(line.chars().next()).is_some_and(|(a, b)| crate::text::cjk_break(a, b));
                *last = format!("{last}{}{line}", if glued { "" } else { " " });
            }
            _ => out.push(line.to_string()),
        }
    }
    out
}

/// As few lines as `max` takes, in the narrowest width that still needs no more.
fn balanced(text: &mut Text, passage: &str, px: u32, max: i32) -> Vec<String> {
    let mut best = text.wrap(Face::Body, px, passage, max);
    let widest = crate::text::line_units(passage).into_iter().map(|(_, word)| text.width(Face::Body, px, word)).max().unwrap_or(0);
    let (mut small, mut large) = (widest.min(max), max);
    while best.len() > 1 && large - small > 4 {
        let middle = (small + large) / 2;
        let lines = text.wrap(Face::Body, px, passage, middle);
        if lines.len() > best.len() {
            small = middle;
        } else {
            (large, best) = (middle, lines);
        }
    }
    best
}

/// The subtitle on a screen of this size; every line centred. The film's own words are never translated.
pub fn subtitle_raster(text: &mut Text, words: &str, view: (u32, u32)) -> Raster {
    let px = type_px(view);
    let tall = type_scale::px(px) as i32;
    let (pad_x, pad_y, step) = (tall * 2 / 3, tall / 3, tall * 5 / 4);
    let max = view.0 as i32 - 2 * margin(view) - 2 * pad_x;
    text.literal(|text| {
        let lines = subtitle_lines(text, words, px, max);
        let widths: Vec<i32> = lines.iter().map(|l| text.width(Face::Body, px, l)).collect();
        let w = widths.iter().max().copied().unwrap_or(0).min(max) + 2 * pad_x;
        let h = tall + (lines.len() as i32 - 1).max(0) * step + 2 * pad_y;
        paint(w, h, tall / 3, |c| {
            for (i, (line, width)) in lines.iter().zip(&widths).enumerate() {
                text.draw(c, Face::Body, px, (w - width) / 2, pad_y + tall * 4 / 5 + i as i32 * step, INK, line);
            }
        })
    })
}

/// The bar on a screen of this size: a message, then the time and the volume, then the place in the film.
pub fn bar_raster(text: &mut Text, bar: &Bar, view: (u32, u32)) -> Raster {
    let px = type_px(view);
    let tall = type_scale::px(px) as i32;
    let (pad, step, line) = (tall / 2, tall * 5 / 4, (tall / 5).max(4));
    let w = view.0 as i32 - 2 * margin(view);
    let inner = w - 2 * pad;
    text.literal(|text| {
        let note = if bar.note.is_empty() { Vec::new() } else { text.wrap_prose_at_most(Face::Body, px, &bar.note, inner, NOTE_LINES) };
        let h = pad + note.len() as i32 * step + tall + pad / 2 + line + pad;
        let long = bar.pos_us.max(bar.dur_us.unwrap_or(0)) >= 3_600_000_000;
        let end = bar.dur_us.map_or("--:--".to_string(), |d| time_text(d, long));
        paint(w, h, tall / 2, |c| {
            let mut y = pad;
            for l in &note {
                text.draw(c, Face::Body, px, pad, y + tall * 4 / 5, INK, l);
                y += step;
            }
            state_sign(c, bar.state, pad, y + tall / 8, tall * 3 / 4);
            let base = y + tall * 4 / 5;
            let from = pad + tall * 5 / 4;
            let left = from + text.draw(c, Face::Body, px, from, base, INK, &time_text(bar.pos_us, long));
            let right = w - pad - text.width(Face::Body, px, &end);
            text.draw(c, Face::Body, px, right, base, INK, &end);
            if let Some(volume) = bar.volume {
                // A loudspeaker and its level, between the two times.
                let number = volume.to_string();
                let (sign, gap) = (tall * 3 / 4, tall / 3);
                let widest = text.width(Face::Body, px, "100");
                let level = (right - left - 4 * gap - sign - widest).min(inner / 4).max(0);
                let x = (left + right - (sign + level + widest + 2 * gap)) / 2;
                speaker(c, x, y + tall / 8, sign);
                let (lx, ly) = (x + sign + gap, y + tall / 2 - line / 2);
                c.rect(lx, ly, level, line, TRACK);
                c.rect(lx, ly, level * i32::from(volume) / 100, line, INK);
                text.draw(c, Face::Body, px, lx + level + gap, base, INK, &number);
            }
            y += tall + pad / 2;
            c.rect(pad, y, inner, line, TRACK);
            if let Some(dur) = bar.dur_us.filter(|d| *d > 0) {
                let done = (i64::from(inner) * bar.pos_us.clamp(0, dur) / dur) as i32;
                c.rect(pad, y, done, line, INK);
            }
        })
    })
}

/// A triangle, two bars or three dots, `size` large.
fn state_sign(c: &mut Canvas, state: State, x: i32, y: i32, size: i32) {
    match state {
        State::Plays => {
            for row in 0..size {
                let from_edge = row.min(size - 1 - row);
                c.rect(x, y + row, (2 * from_edge * 9 / 10).max(1), 1, INK);
            }
        }
        State::Paused => {
            for at in [0, size * 5 / 9] {
                c.rect(x + at, y, size / 3, size, INK);
            }
        }
        State::Waits => {
            let dot = (size / 5).max(2);
            for i in 0..3 {
                c.rect(x + i * dot * 2, y + (size - dot) / 2, dot, dot, INK);
            }
        }
    }
}

fn speaker(c: &mut Canvas, x: i32, y: i32, size: i32) {
    c.rect(x, y + size / 3, size / 3, size / 3, INK);
    for col in 0..size / 3 {
        let half = size / 6 + col * size / (size.max(3) / 3 * 3);
        c.rect(x + size / 3 + col, y + size / 2 - half, 1, 2 * half, INK);
    }
}

#[derive(Default)]
struct Piece {
    texture: Option<glow::Texture>,
    /// What it was painted for.
    of: Option<(String, (u32, u32), bool)>,
    size: (i32, i32),
}

/// Draws [`Texts`] over a picture that is on the screen already.
pub struct Layer {
    program: glow::Program,
    rect: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha: Option<glow::UniformLocation>,
    text: Text,
    texts: Texts,
    sub: Piece,
    bar: Piece,
}

impl Layer {
    /// On the context that is current. An error carries the shader log.
    pub fn new(gl: &glow::Context) -> Result<Layer, String> {
        let program = crate::video_program::ProgramCache::for_context(gl).compile_or_load(gl, crate::overlay::VS, crate::overlay::FS)?;
        // SAFETY: the program was made on this context.
        let find = |name| unsafe { gl.get_uniform_location(program, name) };
        Ok(Layer {
            rect: find("rect"), tex: find("tex"), alpha: find("alpha"), program, text: Text::new(), texts: Texts::default(), sub: Piece::default(),
            bar: Piece::default(),
        })
    }

    pub fn show(&mut self, texts: Texts) {
        self.texts = texts;
    }

    /// Over what is on the screen, in the screen's own pixels: the bar at the bottom, the subtitle above it.
    pub fn draw(&mut self, gl: &glow::Context, view_w: u32, view_h: u32) {
        let view = (view_w, view_h);
        let bar = Bar::from_wire(&self.texts.seek);
        if self.texts.sub.is_empty() && bar.is_none() {
            return;
        }
        let (gap, large) = (margin(view), self.texts.large);
        let mut bottom = view_h as i32 - gap;
        // SAFETY: plain draws with this layer's own program and textures on their context.
        unsafe {
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.use_program(Some(self.program));
            gl.active_texture(glow::TEXTURE0);
            gl.uniform_1_i32(self.tex.as_ref(), 0);
            gl.uniform_1_f32(self.alpha.as_ref(), 1.0);
        }
        if let Some(bar) = bar {
            let text = &mut self.text;
            self.bar.paint(gl, &self.texts.seek, view, large, |_| bar_raster(text, &bar, view));
            bottom -= self.bar.size.1;
            self.bar.put(gl, self.rect.as_ref(), bottom, view);
            bottom -= gap / 2;
        }
        if !self.texts.sub.is_empty() {
            let text = &mut self.text;
            self.sub.paint(gl, &self.texts.sub, view, large, |words| subtitle_raster(text, words, view));
            self.sub.put(gl, self.rect.as_ref(), bottom - self.sub.size.1, view);
        }
        // SAFETY: as above.
        unsafe { gl.disable(glow::BLEND) };
    }
}

impl Piece {
    fn paint(&mut self, gl: &glow::Context, words: &str, view: (u32, u32), large: bool, raster: impl FnOnce(&str) -> Raster) {
        if self.of.as_ref().is_some_and(|(w, v, l)| w == words && *v == view && *l == large) {
            return;
        }
        let Raster { w, h, px } = sized(large, || raster(words));
        let rgba: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8, (p >> 24) as u8]).collect();
        // SAFETY: `rgba` holds w * h pixels of four bytes.
        unsafe {
            if self.texture.is_none() {
                self.texture = gl.create_texture().ok();
            }
            gl.bind_texture(glow::TEXTURE_2D, self.texture);
            for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
            }
            // The video renderer leaves its own row length and alignment set.
            gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, Some(&rgba));
        }
        self.size = (w, h);
        self.of = Some((words.to_string(), view, large));
    }

    /// One pixel of the piece on one of the screen, centred from left to right.
    fn put(&self, gl: &glow::Context, rect: Option<&glow::UniformLocation>, y: i32, (view_w, view_h): (u32, u32)) {
        let ((w, h), (vw, vh)) = (self.size, (view_w as f32, view_h as f32));
        let x = (view_w as i32 - w) / 2;
        let ndc = |px: i32, total: f32| px as f32 / total * 2.0 - 1.0;
        // SAFETY: a quad with the program `Layer::draw` has bound.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, self.texture);
            gl.uniform_4_f32(rect, ndc(x, vw), -ndc(y + h, vh), ndc(x + w, vw), -ndc(y, vh));
            gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_at_600_bytes_and_never_through_a_character() {
        assert_eq!(cut("short"), "short");
        assert_eq!(cut(&"a".repeat(700)).len(), 600);
        assert_eq!(cut(&"€".repeat(300)).len(), 600);
        assert_eq!(cut(&format!("a{}", "€".repeat(300))).len(), 598);
        let cues = [Cue { from_us: 0, to_us: 10, text: "字".repeat(500) }];
        assert_eq!(subtitle(&cues, 5).len(), 600);
    }

    #[test]
    fn a_subtitle_shows_from_its_first_moment_to_just_before_its_last() {
        let cue = |from_us, to_us, text: &str| Cue { from_us, to_us, text: text.into() };
        let cues = [cue(1_000, 2_000, " One \n\nTwo\n"), cue(1_500, 3_000, "Three")];
        let at = [999, 1_000, 1_500, 2_000, 3_000].map(|t| subtitle(&cues, t));
        assert_eq!(at, ["", "One\nTwo", "One\nTwo\nThree", "Three", ""]);
    }

    #[test]
    fn the_bar_reads_back_and_a_long_message_never_breaks_it() {
        let bar = Bar { pos_us: 75_000_000, dur_us: Some(4_980_000_000), state: State::Plays, volume: Some(40), note: "Subtitles: off; ok".into() };
        assert_eq!(bar.to_wire(), "75;4980;play;40;Subtitles: off; ok");
        assert_eq!(Bar::from_wire(&bar.to_wire()), Some(bar.clone()));
        let bare = Bar { pos_us: 0, dur_us: None, state: State::Waits, volume: None, note: String::new() };
        assert_eq!(Bar::from_wire(&bare.to_wire()), Some(bare));
        let long = Bar { note: "ß".repeat(900), ..bar };
        assert!(long.to_wire().len() <= MAX_TEXT && Bar::from_wire(&long.to_wire()).is_some());
        for broken in ["", "1", "1;2;dance;;", "-1;2;play;;", "1;2;play;101;", "1;2;play;4"] {
            assert_eq!(Bar::from_wire(broken), None, "{broken}");
        }
        assert_eq!([time_text(125_000_000, false), time_text(125_000_000, true), time_text(3_725_000_000, false)], ["2:05", "0:02:05", "1:02:05"]);
    }

    /// In both styles and both sizes on every handheld's screen: what the film broke into lines too long for the screen leaves no
    /// scrap of a line between long ones, takes no more lines than it needs, and loses no word.
    #[test]
    fn a_subtitle_too_wide_for_the_screen_is_broken_evenly() {
        let films = [
            "We followed the light along the old harbour road tonight\nand every window was still warm behind the glass.",
            "Wir folgten dem Licht die alte Hafenstrasse entlang und\njedes Fenster war noch warm.",
            "[00:04] Warme Laternen glühen über der Bucht.\nUmlaute: ä ö ü ß.",
        ];
        let mut broken = 0;
        for (style, letters) in crate::font_style::ROW {
            let _style = crate::font_style::for_this_thread(style, letters);
            for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                type_scale::set(size);
                for view in [(640, 480), (720, 720), (1024, 768), (1240, 1080), (1280, 720), (1920, 1080)] {
                    let (mut text, px) = (Text::new(), type_px(view));
                    let tall = type_scale::px(px) as i32;
                    let max = view.0 as i32 - 2 * margin(view) - 2 * (tall * 2 / 3);
                    text.literal(|text| {
                        for film in films {
                            let lines = subtitle_lines(text, film, px, max);
                            let case = format!("{view:?} {style:?} {letters:?} {size:?}: {lines:?}");
                            let widths: Vec<i32> = lines.iter().map(|l| text.width(Face::Body, px, l)).collect();
                            assert!(widths.iter().all(|w| *w <= max), "{case}");
                            assert_eq!(lines.join(" "), film.replace('\n', " "), "{case}");
                            if film.lines().all(|l| text.width(Face::Body, px, l) <= max) {
                                assert_eq!(lines, film.lines().collect::<Vec<_>>(), "{case}: as the film has it");
                                continue;
                            }
                            broken += 1;
                            assert!(lines.len() <= text.wrap(Face::Body, px, &film.replace('\n', " "), max).len().max(film.lines().count() + 1), "{case}: more lines than it takes");
                            // A sentence of its own may be short; within one no line is.
                            if !film.contains(".\n") {
                                assert!(widths.iter().min().unwrap() * 2 > *widths.iter().max().unwrap(), "{case}: {widths:?}");
                            }
                        }
                    });
                }
            }
        }
        type_scale::set(type_scale::TextSize::Normal);
        assert!(broken > 10, "the lines were too wide on some screens: {broken}");
    }

    #[test]
    fn speakers_stay_apart_and_two_ideographs_get_no_space_between_them() {
        assert_eq!(passages(&["- Then let us", "go home.", "- Now?"], |_| false), ["- Then let us go home.", "- Now?"]);
        assert_eq!(passages(&["窗户还", "亮着"], |_| false), ["窗户还亮着"]);
        assert_eq!(passages(&["One.", "Two"], |l| l.ends_with('.')), ["One.", "Two"]);
    }

    /// Every handheld's screen, in both styles and both sizes: nothing is wider or higher than what the screen has for it.
    #[test]
    fn both_texts_stay_on_every_screen() {
        let long = "And if we do not find the harbour before the fog comes down again, nobody will ever know that we were here at all.\n- Then let us go.\n- Now?";
        for (style, letters) in crate::font_style::ROW {
            let _style = crate::font_style::for_this_thread(style, letters);
            for size in [type_scale::TextSize::Normal, type_scale::TextSize::Large] {
                type_scale::set(size);
                for view in [(640, 480), (720, 720), (960, 720), (1024, 768), (1280, 720), (1920, 1080), (2560, 1600)] {
                    let mut text = Text::new();
                    let (vw, vh) = (view.0 as i32, view.1 as i32);
                    let bar = Bar { pos_us: 3_725_000_000, dur_us: Some(35_999_000_000), state: State::Plays, volume: Some(100), note: long.replace('\n', " ") };
                    let (sub, bar) = (subtitle_raster(&mut text, long, view), bar_raster(&mut text, &bar, view));
                    let case = format!("{view:?} {style:?} {letters:?} {size:?}: {}x{} and {}x{}", sub.w, sub.h, bar.w, bar.h);
                    // The longest of both at once still leaves a fifth of the picture free.
                    assert!(sub.w <= vw && bar.w <= vw && sub.h + bar.h + 3 * margin(view) < vh * 4 / 5, "{case}");
                    // The letters keep off the edge of their ground.
                    for r in [&sub, &bar] {
                        let ink = |x: i32, y: i32| r.px[(y * r.w + x) as usize] & 0xff > 0x80;
                        assert!((0..r.h).all(|y| !ink(1, y) && !ink(r.w - 2, y)) && (0..r.w).all(|x| !ink(x, 1) && !ink(x, r.h - 2)), "{case}");
                        assert!(r.px.iter().filter(|p| **p & 0xff > 0x80).count() > 200, "{case}");
                    }
                }
            }
        }
        type_scale::set(type_scale::TextSize::Normal);
    }
}
