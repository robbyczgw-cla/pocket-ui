//! Anti-aliased text with the embedded Barlow fonts (or a store theme's, see `fonts_dir`),
//! rasterised once per glyph and size. Every size a painter asks for goes through Settings → Text size
//! (`crate::type_scale::px`) first, so the cache holds each glyph at the size it is painted at, Normal and Large side
//! by side: switching the size draws the new size's glyphs once, nothing is thrown away or drawn again.
//!
//! A letter Barlow lacks comes from a second font: hangul from the Korean fonts pocket-ui ships, ideographs, kana and
//! CJK punctuation from its Chinese ones (`shipped_glyph`: Galmuri11 or Fusion Pixel next to a pixel face, Noto Sans KR or
//! SC next to any other), anything else from the system's Noto Sans CJK (`text_fallback`), fitted to the face's capitals
//! and weight, and kept apart in a cache of its own of at most `FALLBACK_BYTES`. Without any of them a name is written in
//! Latin letters where that can be done (kana, hangul) and
//! the letters nothing can say are left out (`latinise`): never "?" and never an empty box.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

/// Fast non-cryptographic hasher for internal glyph cache keys (trusted integers/chars only).
#[derive(Default)]
struct FastHasher(u64);

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0.rotate_left(5) ^ b as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.0 = (self.0.rotate_left(5) ^ i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

use fontdue::{Font, FontSettings, Metrics};

use crate::gfx::Canvas;
use crate::font_style::{self, FontStyle, RetroLetters};
use crate::text_fallback::{Fallback, Fit};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Face {
    /// Barlow Condensed SemiBold: titles on spines and labels.
    Title,
    /// Barlow Medium: meta text and hints.
    Body,
    /// Barlow Condensed SemiBold (or a store theme's title face) whatever Theme → Font says: a spine's last try in a
    /// wider font before its title is cut (`media::spine_fit`).
    Narrow,
}

impl Face {
    /// Which of the two fitted faces' slots (`Text::scale`, the fallback's fits) a face goes by: Narrow is a title.
    fn slot(self) -> usize {
        match self {
            Face::Body => 1,
            Face::Title | Face::Narrow => 0,
        }
    }
}

type Glyph = (Metrics, Vec<u8>);
type Key = (Face, u32, char);

pub struct Text {
    title: Arc<Font>,
    body: Arc<Font>,
    /// How much larger each face is painted than the size asked for (`font_style`: an alternative face fitted to
    /// Barlow's capitals); 1.0 for Barlow and a theme's own faces.
    scale: [f32; 2],
    /// A pixel face's pixel in ems for each (`font_style::Alt::grid`), 0 for the others: `raster` paints it crisp.
    grid: [f32; 2],
    /// Whether each face's digits and look-alike capitals come from Retro's LCD set (`font_style::Alt::lcd`).
    lcd: [bool; 2],
    /// Whether each face's letters stand a font pixel closer (`font_style::Alt::tight`).
    tight: [bool; 2],
    /// Whether each face's font pixels are sized in the screen's pixels (`font_style::Alt::screen_grid`).
    screen_grid: [bool; 2],
    /// Canvas pixels per screen pixel the glyphs were drawn for (`scaled_layout::step`), followed as the style is.
    step: u32,
    /// The faces of Barlow, or of the store theme that replaced them (`new`): what a style that leaves a face alone
    /// (Pixel's body) or the Barlow style itself uses, and `themed`: which of the two came from the store, which no
    /// style replaces.
    base: [Arc<Font>; 2],
    /// Parsed lazily on first `Face::Narrow` use when constructed via `Text::retro_only`.
    narrow_lazy: Option<std::cell::OnceCell<Arc<Font>>>,
    themed: [bool; 2],
    /// The style `title` and `body` are in now, and the one this Text is held to whatever the setting says
    /// (`pinned`: safe mode, the tests), else `font_style::get()` is followed (`sync`).
    style: FontStyle,
    /// Retro's letters the faces are in (`font_style::retro_letters`), followed as the style is.
    letters: RetroLetters,
    pinned: Option<FontStyle>,
    /// `prewarm` has been asked for: asked again when the style changes.
    prewarmed: bool,
    cache: FastMap<Key, Glyph>,
    /// The glyphs of `cache` at half size for a canvas painted natively at 2:1 (`gfx::Canvas::screen`), one per place
    /// within a screen pixel (x and y even or odd, `gfx::half_mask`): (width, height, coverage). Go with `cache`.
    half: FastMap<(Key, u8), (usize, usize, Vec<u8>)>,
    /// Which glyphs of `cache` came from the fallback font (`text_fallback`): a library of Japanese names can ask for
    /// thousands, so they are dropped once they pass `FALLBACK_BYTES` (and drawn again as they are needed).
    more: Vec<Key>,
    /// The bytes they take.
    more_bytes: usize,
    /// How many they may take: `FALLBACK_BYTES`, less in a `helper`.
    fallback_cap: usize,
    /// The fallback font's file (`text_fallback::path`), opened the first time a letter needs it.
    fallback_path: Option<PathBuf>,
    /// Ideographs and kana from the Chinese font files pocket-ui ships (`text_fallback::cjk`): false only in tests of a
    /// card without them (`without_own_cjk`).
    own_cjk: bool,
    /// The interface is Japanese: ideographs and kana in their Japanese forms (`text_fallback::cjk_ja`); `sync` drops the
    /// glyphs drawn in the other forms when the language changes.
    cjk_ja: bool,
    /// Not tried yet; tried: the font and its fit to the title face and the body face, or `None` without one.
    fallback: Option<Option<(Arc<Fallback>, [Fit; 2])>>,
    /// The glyphs a thread draws ahead of time (`prewarm`), taken in at the first glyph the cache lacks.
    warm: Option<mpsc::Receiver<Vec<(Key, Glyph)>>>,
    /// The same for the library's names that need the fallback font (`prewarm_names`).
    warm_names: Option<mpsc::Receiver<Vec<(Key, Glyph)>>>,
    /// How many glyphs were drawn on the spot, in a frame (`drawn_on_the_spot`).
    drawn: usize,
    /// The interface's language (`crate::i18n`): every public method below paints, measures, fits and wraps the
    /// translation of the string it is given, so the callers keep their English strings.
    tr: crate::i18n::Cache,
    /// Off while the manual's English pages are painted (`set_translate`).
    raw: bool,
    /// What `latinise::fold` made of the strings with letters no face of this style has (`None`: nothing to do), and
    /// which letters are drawable (`covers`); both of the faces in use, so they go with the cache.
    folded: HashMap<Box<str>, Option<Arc<str>>>,
    covered: HashMap<char, bool>,
    /// A literal game/system name also bypasses device-specific wording substitutions.
    naming: bool,
    /// Painting another controller's buttons (`other_pad`): its HOME stays HOME.
    other_pad: bool,
    /// For the snapshot checks only (`i18n::recording`): the first pieces of words `wrap` broke inside, so that one that
    /// is painted is noted (`i18n::note_broken`); a wrap only measured to try a size is not.
    broken: std::collections::HashSet<String>,
    /// Lines `wrap` and `fit` made of a line that keeps its words on every handheld (`i18n::sync_line`: Pocket Sync's
    /// "Pocket" is any handheld): painted next, they keep them too, not only the whole line.
    kept: std::collections::HashSet<String>,
}

/// `Text::helper` goes to another thread: a field that can't (an `Rc`) shows here.
const _: () = {
    const fn sent<T: Send>() {}
    sent::<Text>();
};

impl Default for Text {
    fn default() -> Self {
        Self::new()
    }
}

/// What `Text::prewarm` draws: the sizes of the body type (the status corner 28 and 30, a row 36, a heading 46, the
/// pause menu 21) and of the titles (50), for ASCII and `PREWARM_MORE`.
const PREWARM: [(Face, &[u32]); 2] = [(Face::Body, &[21, 28, 30, 36, 46]), (Face::Title, &[50])];
/// The letters of German and the marks of Settings' values besides ASCII.
const PREWARM_MORE: &str = "ÄÖÜäöüßáéíóúñÁÉÍÓÚÑãõâêôçÃÕÂÊÔÇà¿¡“”…‹›·–×°→èûïîùœëÈÀÉÙÎÏŒòì«»\u{a0}\u{200b}";
/// The sizes games' names are painted at (the rows of a list and of search 37, the card's title 50 and 67, a cover's
/// caption 44, the hints and meta lines 28 and 30), at which `prewarm_names` draws their CJK letters ahead.
const PREWARM_NAMES: [(Face, &[u32]); 2] = [(Face::Title, &[37, 44, 50, 67]), (Face::Body, &[28, 30])];
/// At most this many different letters of the names are drawn ahead (the most frequent first).
const PREWARM_NAMES_MAX: usize = 1200;
/// At most this many bytes of fallback glyphs are kept (`Text::more`): about 3000 Japanese letters at 37 to 67 px.
pub const FALLBACK_BYTES: usize = 8 << 20;
/// The same for a `Text::helper`, which lives for a part of one frame and there may be three of them.
pub const HELPER_FALLBACK_BYTES: usize = 1 << 20;
/// How much bolder the fallback (Noto Sans CJK Regular) is painted next to each face, in ems: Barlow Condensed
/// SemiBold's titles, Barlow Medium's body text.
const FALLBACK_BOLD: [f32; 2] = [0.04, 0.018];

/// Type from the store (a theme package): `title.ttf` and `body.ttf` in here replace the embedded
/// faces. `POCKETUI_DATA` moves it with the rest of pocket-ui's data.
pub fn fonts_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var("POCKETUI_DATA").unwrap_or_else(|_| "/storage/.config/pocket-ui".into())).join("fonts")
}

/// How a pixel face's glyphs are laid on its grid (`font_style::Alt`): its letters' spacing (`tight`) and the size of
/// its font pixels (`screen_grid`), apart.
#[derive(Clone, Copy, Default)]
struct Pixels {
    tight: bool,
    screen_grid: bool,
}

/// A glyph as `Text` paints it. A character the font has no picture for would come out as an empty box ("Ünïcödé ▯
/// Spiel", first-run test 2026-10-24, finding #9): it is left out (a tick, a star, an emoji, a zero-width mark; and a
/// letter that `translated` did not write in Latin letters, `latinise`, which used to be painted as "?"). Decided once
/// per character and size, when the glyph enters the cache: nothing per frame.
#[allow(clippy::too_many_arguments)]
fn raster(font: &Font, scale: f32, grid: f32, lcd: bool, pixels: Pixels, step: u32, plain: &Font, ch: char, px: u32) -> Glyph {
    // Retro's digits in Pixelify's letters (`retro::Digits`): Barlow's as they are, or the LCD set on the pixel face's
    // grid; its "B" and "Z" from that set whatever the digits are (`retro::lcd_letter`). Departure Mono's are its own.
    if grid > 0.0 && lcd && ch.is_ascii_digit() {
        match crate::retro::digits() {
            crate::retro::Digits::Plain => return raster(plain, 1.0, 0.0, false, Pixels::default(), 1, plain, ch, px),
            crate::retro::Digits::Lcd => {
                let rows = &crate::retro::LCD[(ch as u8 - b'0') as usize];
                return lcd_glyph(font, on_grid(px as f32 * scale, grid), grid, step, ch, rows, if ch == '1' { 3 } else { 5 });
            }
            crate::retro::Digits::Pixelify => {}
        }
    }
    if let Some(rows) = crate::retro::lcd_letter(ch).filter(|_| grid > 0.0 && lcd) {
        return lcd_glyph(font, on_grid(px as f32 * scale, grid), grid, step, ch, rows, 5);
    }
    // `scale` fits an alternative face to Barlow's capitals (1.0 for Barlow: the size as it was).
    let px = if scale == 1.0 { px as f32 } else { px as f32 * scale };
    let px = if pixels.screen_grid { on_screen_grid(px, grid, step) } else { on_grid(px, grid) };
    // A letter no face has is left out, never painted as "?" or an empty box: `Text::translated` has written such
    // names in Latin letters long before (`latinise::fold`); this is only for what slipped past it.
    if font.lookup_glyph_index(ch) == 0 && ch != '?' {
        return (Metrics::default(), Vec::new());
    }
    let n = if grid > 0.0 { (px * grid).round().max(1.0) as u32 } else { 0 };
    let (mut metrics, mut bitmap) = if grid > 0.0 && !pixels.screen_grid && step > 1 && n >= step * 2 && n % step == 0 {
        // Rasterise at the panel's pixel size (`n / step` screen px per font pixel) and expand each crisp pixel to
        // `step x step` canvas pixels so fractional TTF outline offsets never spill onto odd canvas rows or columns
        // and turn into half-grey edges when painted at 2:1 (`Canvas::screen`).
        let (mut m, mut small) = font.rasterize(ch, px / step as f32);
        for v in &mut small {
            *v = if *v >= 128 { 255 } else { 0 };
        }
        let s = step as usize;
        let (w, h) = (m.width * s, m.height * s);
        let mut big = vec![0u8; w * h];
        for y in 0..m.height {
            for x in 0..m.width {
                let v = small[y * m.width + x];
                if v != 0 {
                    for dy in 0..s {
                        let row = (y * s + dy) * w + x * s;
                        big[row..row + s].fill(v);
                    }
                }
            }
        }
        m.xmin *= step as i32;
        m.ymin *= step as i32;
        m.width = w;
        m.height = h;
        m.advance_width *= step as f32;
        (m, big)
    } else {
        font.rasterize(ch, px)
    };
    // A pixel face: every screen pixel in or out, as the font's own pixels are (`on_grid`), and each letter a whole
    // number of font pixels on from the last, so the gaps between letters are even ("ha t" in "hat" otherwise).
    if grid > 0.0 {
        for v in &mut bitmap {
            *v = if *v >= 128 { 255 } else { 0 };
        }
        metrics.advance_width = whole_pixels(metrics.advance_width, px, grid);
        // One font pixel closer where the ink ends a whole font pixel before the next letter (`Alt::tight`).
        let n = (px * grid).round().max(1.0);
        if pixels.tight && !font_style::departure_wide() && (metrics.xmin + metrics.width as i32) as f32 <= metrics.advance_width - n {
            metrics.advance_width -= n;
        }
    }
    (metrics, bitmap)
}

/// `ch` drawn from `rows` (seven rows, `cols` pixels across from bit 4; `retro::LCD`) for a pixel face painted at `px`
/// (on its grid of `grid` ems): as wide, as far in and as far apart as the face's own `ch`, its seven rows the face's
/// capitals' height.
fn lcd_glyph(font: &Font, px: f32, grid: f32, step: u32, ch: char, rows: &[u8; 7], cols: usize) -> Glyph {
    let own = font.metrics(ch, px);
    let n = (px * grid).round().max(1.0) as usize;
    let (w, h) = (cols * n, 7 * n);
    let mut bitmap = vec![0u8; w * h];
    for (r, bits) in rows.iter().enumerate() {
        for col in 0..cols {
            if bits & (0b10000 >> col) != 0 {
                for y in r * n..(r + 1) * n {
                    bitmap[y * w + col * n..y * w + (col + 1) * n].fill(255);
                }
            }
        }
    }
    let mut xmin = own.bounds.xmin.round() as i32;
    if step > 1 && n >= step as usize * 2 && n % step as usize == 0 {
        let s = step as i32;
        xmin = ((xmin as f32 / s as f32).round() as i32) * s;
    }
    let metrics = Metrics { xmin, ymin: 0, width: w, height: h, advance_width: whole_pixels(own.advance_width, px, grid), ..own };
    (metrics, bitmap)
}

/// `advance` of a pixel face painted at `px` (its pixel `grid` ems) in whole font pixels.
fn whole_pixels(advance: f32, px: f32, grid: f32) -> f32 {
    let n = (px * grid).round().max(1.0);
    (advance / n).round() * n
}

/// The size `px` of a pixel face whose pixel is `grid` ems (`font_style::Alt::grid`; 0: any other face, `px` as it
/// is) rounded to whole screen pixels per font pixel, at least two: Pixelify between two such sizes paints strokes of
/// two and three pixels with grey edges.
fn on_grid(px: f32, grid: f32) -> f32 {
    if grid <= 0.0 {
        return px;
    }
    (px * grid).round().max(2.0) / grid
}

/// `on_grid` for a face whose pixels are sized in the screen's pixels (`font_style::Alt::screen_grid`): with `step`
/// canvas pixels to one of the screen's (`scaled_layout::step`), the canvas pixels per font pixel are a multiple of
/// `step`, at least two, and halfway between two the smaller. On a 2:1 panel one half step more: one and a half screen
/// pixels from where `on_grid` rounds to them up to where two begin. One screen pixel left Departure Mono's eight-pixel
/// capitals too small to read on a 640x480 screen, two are Large's step; one and a half is the size Pixelify takes there,
/// painted the same way (each screen pixel the mean of its canvas pixels, `gfx::half_mask`).
pub(crate) fn on_screen_grid(px: f32, grid: f32, step: u32) -> f32 {
    let s = step.max(1) as f32;
    let screen = (px * grid / s - 0.5).ceil().max(1.0);
    if step >= 2 && screen == 1.0 && px * grid >= HALF_STEP * s - 0.5 {
        return (HALF_STEP * s).round() / grid;
    }
    (screen * s).max(2.0) / grid
}

/// Screen pixels per font pixel of the one half step `on_screen_grid` takes on a 2:1 panel.
pub(crate) const HALF_STEP: f32 = 1.5;

/// `ch` from the fallback font in `path`, fitted to `face`; opens the font the first time (`text_fallback::open`, the
/// state in `fallback`). `None` when there is none or it lacks `ch` too: then nothing (`raster`).
#[allow(clippy::too_many_arguments)]
fn fallback_glyph(fallback: &mut Option<Option<(Arc<Fallback>, [Fit; 2])>>, path: Option<&std::path::Path>, title: &Font, body: &Font, scale: [f32; 2], face: Face, px: u32, ch: char) -> Option<Glyph> {
    let (font, fits) = fallback.get_or_insert_with(|| open_fallback(path, title, body, scale)).as_ref()?;
    font.raster(ch, px, fits[face.slot()])
}

/// `ch` from a font pocket-ui ships for `font`, the face it stands in for (painted at `scale` times the size, its pixel
/// `grid` ems: `raster`'s): hangul from the Korean ones (`text_fallback::korean`), ideographs, kana and CJK punctuation
/// from the Chinese ones (`text_fallback::cjk`, files on the card); `None` for any other letter or one they lack (then
/// the system's CJK font is asked). A pixel face gets the pixel font (Galmuri11, Fusion Pixel 12px) on a whole number of
/// the screen's pixels (`step`), each of its pixels as big as the face's own or the step smaller, so both read as one
/// grid; the letter stands on the baseline and goes down by whole pixels to half of what it stands taller than the
/// capitals (one pixel next to Departure Mono's eight-pixel capitals). Any other face gets Noto Sans KR or SC fitted like
/// the system's font (`fits`: its ideographs as high as the capitals and a sixth, centred on them, as bold as the face).
#[allow(clippy::too_many_arguments)]
fn shipped_glyph(font: &Font, scale: f32, grid: f32, tight: Option<u32>, step: u32, title: &Font, body: &Font, scales: [f32; 2], slot: usize, px: u32, ch: char, own_cjk: bool, ja: bool) -> Option<Glyph> {
    use crate::text_fallback::{cjk_font, cjk_has, korean, korean_has, CJK_PIXEL_DROP, KOREAN_PIXEL_ROWS};
    let korean_letter = korean_has(ch);
    if !korean_letter && !(own_cjk && cjk_has(ch)) {
        return None;
    }
    // In a Japanese interface the Japanese letter forms (`ja`), else the Chinese ones.
    let sans = if korean_letter { korean(false)? } else { cjk_font(false, ja, ch)? };
    if grid > 0.0 {
        let pixel = if korean_letter {
            korean(true).filter(|f| f.has(ch))
        } else {
            cjk_font(true, ja, ch).filter(|f| f.has(ch))
        };
        if let Some(f) = pixel {
            let sized = px as f32 * scale;
            let sized = match tight {
                Some(step) => on_screen_grid(sized, grid, step),
                None => on_grid(sized, grid),
            };
            let own = (sized * grid).round().max(1.0) as u32;
            let step = step.max(1);
            let n = (own / step * step).max(step);
            let cap = font.metrics('H', sized).height as i32;
            let over = (KOREAN_PIXEL_ROWS * n as i32 - cap).max(0);
            let rise = -(over / 2 / n as i32) * n as i32;
            // Fusion Pixel's letters stand a pixel lower than Galmuri's: up by it, on the same line as hangul.
            let drop = if korean_letter { 0 } else { CJK_PIXEL_DROP * n as i32 };
            return f.raster_pixels(ch, n, rise + drop);
        }
    }
    sans.raster(ch, px, fits(&sans, title, body, scales)[slot])
}

/// The fallback font in `path` and its fit to the two faces, `None` without one (`text_fallback::open`).
fn open_fallback(path: Option<&std::path::Path>, title: &Font, body: &Font, scale: [f32; 2]) -> Option<(Arc<Fallback>, [Fit; 2])> {
    let font = path.and_then(crate::text_fallback::open)?;
    let fits = fits(&font, title, body, scale);
    Some((font, fits))
}

/// The memory a fallback glyph takes in the cache (`Text::more_bytes`).
fn glyph_bytes(glyph: &Glyph) -> usize {
    glyph.1.len() + std::mem::size_of::<(Key, Glyph)>()
}

/// The fit of the fallback font to the title face and the body face (`Fit::to`): its ideographs as high as their
/// capitals and a little more, centred on them, as bold as they are.
fn fits(fallback: &Fallback, title: &Font, body: &Font, scale: [f32; 2]) -> [Fit; 2] {
    // The capitals as painted: an alternative face is scaled to Barlow's (`font_style`).
    let fit = |font: &Font, scale: f32, bold: f32| {
        let b = font.metrics('H', 1000.0).bounds;
        Fit::to(fallback, b.height / 1000.0 * scale, b.ymin / 1000.0 * scale, bold)
    };
    [fit(title, scale[0], FALLBACK_BOLD[0]), fit(body, scale[1], FALLBACK_BOLD[1])]
}

/// The letters of `names` that a face lacks (a Japanese name's), the most frequent first, at most `max`.
fn letters_for_fallback<'a>(title: &Font, body: &Font, names: impl Iterator<Item = &'a str>, max: usize) -> Vec<char> {
    let mut count: HashMap<char, u32> = HashMap::new();
    let mut known: HashSet<char> = HashSet::new();
    for ch in names.flat_map(str::chars) {
        if ch.is_ascii() || ch.is_whitespace() || known.contains(&ch) {
            continue;
        }
        if let Some(n) = count.get_mut(&ch) {
            *n += 1;
        } else if title.lookup_glyph_index(ch) == 0 || body.lookup_glyph_index(ch) == 0 {
            count.insert(ch, 1);
        } else {
            known.insert(ch);
        }
    }
    let mut letters: Vec<(char, u32)> = count.into_iter().collect();
    letters.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    letters.into_iter().take(max).map(|(ch, _)| ch).collect()
}

/// The words of a line, as `wrap` breaks it: between spaces, but never at a no-break space (U+00A0, U+202F): French keeps
/// its `?` `!` `:` `;` `%` and « » with the word before ("Prêt ?"), and a line must not end before them.
fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(|c: char| c.is_whitespace() && c != '\u{a0}' && c != '\u{202f}').filter(|w| !w.is_empty())
}

/// Vietnamese letters with a stacked mark or a hook above (the Latin Extended Additional block's vowels, U+1EA0-U+1EF9):
/// taller than a capital with one accent.
fn stacked_marks(ch: char) -> bool {
    matches!(ch as u32, 0x1EA0..=0x1EF9)
}

/// Where `wrap` may end a line in `s`: each unit with what goes before it when it follows another on the same line.
/// Between words, a space between two (`words`); inside a word of Chinese or Japanese, which have no spaces, before and
/// after every ideograph and kana ("" between), kept with the marks that must not start a line (。，、」） and the small
/// kana) or end one (「（) as kinsoku has it, and Latin letters in such a word ("按A键", "Wi-Fi设置") stay together. A unit
/// wider than the line alone is cut between letters (`Text::pieces`), which is right for hangul as well. Every painter
/// that breaks lines itself takes its units from here, never `split_whitespace` (a Chinese note ran past the screen's
/// edge on the Updates page, 24.11.2026).
pub fn line_units(s: &str) -> Vec<(&'static str, &str)> {
    let mut out = Vec::new();
    for w in words(s) {
        let mut glue = " ";
        let mut from = 0;
        let mut prev: Option<char> = None;
        for (i, ch) in w.char_indices() {
            if let Some(p) = prev {
                if cjk_break(p, ch) {
                    out.push((glue, &w[from..i]));
                    glue = "";
                    from = i;
                }
            }
            prev = Some(ch);
        }
        out.push((glue, &w[from..]));
    }
    out
}

/// Whether a line may end between `a` and `b` of one word (`line_units`): next to an ideograph or kana, unless kinsoku
/// keeps them together.
pub fn cjk_break(a: char, b: char) -> bool {
    let wide = |c: char| matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3000..=0x303F | 0xFF01..=0xFF60);
    (wide(a) || wide(b)) && !NO_LINE_START.contains(b) && !NO_LINE_END.contains(a)
}

/// Kinsoku: marks a line never starts with (closing punctuation, the iteration and length marks, small kana) and ones it
/// never ends with (opening brackets).
const NO_LINE_START: &str = "、。，．：；！？）」』】〉》〕］｝〜ー…‥・ゝゞヽヾ々ぁぃぅぇぉっゃゅょゎァィゥェォッャュョヮヵヶ％,.:;!?)]}%\u{2019}\u{201D}";
const NO_LINE_END: &str = "（「『【〈《〔［｛([{\u{2018}\u{201C}";

impl Text {
    fn with_arc_faces(title: Arc<Font>, body: Arc<Font>, themed: [bool; 2], fallback_path: Option<PathBuf>) -> Self {
        Self {
            base: [title.clone(), body.clone()],
            narrow_lazy: None,
            title,
            body,
            scale: [1.0; 2],
            grid: [0.0; 2],
            lcd: [false; 2],
            tight: [false; 2],
            screen_grid: [false; 2],
            step: 1,
            themed,
            style: FontStyle::Barlow,
            letters: RetroLetters::Departure,
            pinned: None,
            prewarmed: false,
            cache: FastMap::default(),
            half: FastMap::default(),
            more: Vec::new(),
            more_bytes: 0,
            fallback_cap: FALLBACK_BYTES,
            fallback_path,
            own_cjk: true,
            cjk_ja: false,
            fallback: None,
            warm: None,
            warm_names: None,
            drawn: 0,
            tr: Default::default(),
            raw: false,
            folded: HashMap::new(),
            covered: HashMap::new(),
            naming: false,
            other_pad: false,
            broken: Default::default(),
            kept: Default::default(),
        }
    }

    /// Embedded Barlow faces parsed once per process (in parallel on multi-core hosts) and shared via `Arc`.
    fn embedded_barlow() -> &'static (Arc<Font>, Arc<Font>) {
        static EMBEDDED: std::sync::OnceLock<(Arc<Font>, Arc<Font>)> = std::sync::OnceLock::new();
        EMBEDDED.get_or_init(|| {
            let load = |bytes: &[u8]| Arc::new(Font::from_bytes(bytes, FontSettings::default()).expect("embedded font"));
            #[cfg(not(target_arch = "wasm32"))]
            {
                std::thread::scope(|s| {
                    let body = s.spawn(|| load(font_style::BARLOW_BODY));
                    let title = load(font_style::BARLOW_TITLE);
                    (title, body.join().expect("embedded body font"))
                })
            }
            #[cfg(target_arch = "wasm32")]
            {
                (load(font_style::BARLOW_TITLE), load(font_style::BARLOW_BODY))
            }
        })
    }

    /// The embedded Barlow faces only, never a theme's nor the system's CJK font (safe mode, `rescue`).
    pub fn builtin() -> Self {
        let (title, body) = Self::embedded_barlow();
        Self::with_arc_faces(title.clone(), body.clone(), [false; 2], None).pinned_to(FontStyle::Barlow)
    }

    /// Retro letters only, without parsing Barlow's body face: less heap and a shorter start on small handhelds,
    /// pixel for pixel what `builtin().pinned_to(Retro)` paints (`Face::Narrow` parses Barlow's title face lazily).
    pub fn retro_only() -> Self {
        let Some(body) = FontStyle::Retro.fitted().and_then(|f| f.body.as_ref()).map(|b| b.font.clone()) else {
            return Self::builtin().pinned_to(FontStyle::Retro);
        };
        let mut t = Self::with_arc_faces(body.clone(), body, [false; 2], None).pinned_to(FontStyle::Retro);
        t.narrow_lazy = Some(std::cell::OnceCell::new());
        t
    }

    /// [`Text::builtin`] with the system's CJK font behind it, as [`Text::new`] has (opened when a letter first needs it):
    /// the boot picture in pocket-ui's own window (`app_start_wait`), whose line may be Chinese, Japanese or Korean.
    pub fn builtin_with_cjk() -> Self {
        let b = Self::builtin();
        Self::with_arc_faces(b.title.clone(), b.body.clone(), [false; 2], crate::text_fallback::path()).pinned_to(FontStyle::Barlow)
    }

    /// Follows Settings → Look → Style again (`builtin` holds Barlow): the Android launcher and player, which have the
    /// embedded faces only but a Font row of their own.
    pub fn following_font(mut self) -> Self {
        self.pinned = None;
        self.sync();
        self
    }

    /// Held to `style` whatever Settings → Look → Style says: the tests, and safe mode (`builtin`).
    pub fn pinned_to(mut self, style: FontStyle) -> Self {
        self.pinned = Some(style);
        self.sync();
        self
    }

    /// A Text for a thread that paints for this one (`shelf_bake`): the same faces, shared and as this one has them now,
    /// nothing drawn yet, no thread of its own. It names every field: a new one is decided here.
    pub fn helper(&mut self) -> Text {
        self.sync();
        Text {
            title: self.title.clone(),
            body: self.body.clone(),
            scale: self.scale,
            grid: self.grid,
            lcd: self.lcd,
            tight: self.tight,
            screen_grid: self.screen_grid,
            step: self.step,
            base: self.base.clone(),
            narrow_lazy: self.narrow_lazy.clone(),
            themed: self.themed,
            style: self.style,
            letters: self.letters,
            pinned: self.pinned,
            prewarmed: false,
            cache: Default::default(),
            half: Default::default(),
            more: Vec::new(),
            more_bytes: 0,
            fallback_cap: HELPER_FALLBACK_BYTES,
            fallback_path: self.fallback_path.clone(),
            own_cjk: self.own_cjk,
            cjk_ja: self.cjk_ja,
            fallback: self.fallback.clone(),
            warm: None,
            warm_names: None,
            drawn: 0,
            tr: Default::default(),
            raw: self.raw,
            folded: HashMap::new(),
            covered: HashMap::new(),
            naming: self.naming,
            other_pad: self.other_pad,
            broken: Default::default(),
            kept: Default::default(),
        }
    }

    /// The style this Text paints in now.
    pub fn style(&self) -> FontStyle {
        self.style
    }

    /// Follows the style in use (`font_style::get`; Settings → Look → Style): one atomic read, and only when it
    /// changed the faces are swapped and everything drawn with the old ones dropped. The faces of a style are parsed
    /// the first time it is used (`FontStyle::fitted`), not here per frame. A store theme's faces stay.
    fn sync(&mut self) {
        // Japanese letter forms in a Japanese interface: the ideographs drawn in the other forms go.
        let ja = crate::i18n::current() == crate::i18n::Lang::Ja;
        if ja != self.cjk_ja {
            self.cjk_ja = ja;
            self.drop_fallback_glyphs();
            // What a thread still draws ahead (`prewarm_names`) is in the forms of the language before.
            self.warm_names = None;
            self.covered.clear();
            self.folded.clear();
        }
        let want = self.pinned.unwrap_or_else(font_style::get);
        // Retro's letters matter only in Retro: another style keeps its faces when they change.
        let letters = if want == FontStyle::Retro { font_style::effective_letters() } else { self.letters };
        // A face sized in screen pixels (Departure Mono) is drawn anew when the canvas is shown at another scale.
        let step = if self.screen_grid.iter().any(|t| *t) || want == FontStyle::Retro { crate::scaled_layout::step() } else { self.step };
        if want == self.style && letters == self.letters && step == self.step {
            return;
        }
        self.style = want;
        self.letters = letters;
        self.step = step;
        let alt = want.fitted();
        let pick = |i: usize, alt: Option<&font_style::Alt>| match alt {
            Some(a) if !self.themed[i] => (a.font.clone(), a.scale, a.grid, a.lcd, a.tight, a.screen_grid),
            _ => (self.base[i].clone(), 1.0, 0.0, false, false, false),
        };
        let (title, body) = (pick(0, alt.and_then(|a| a.title.as_ref())), pick(1, alt.and_then(|a| a.body.as_ref())));
        (self.title, self.scale[0], self.grid[0], self.lcd[0], self.tight[0], self.screen_grid[0]) = title;
        (self.body, self.scale[1], self.grid[1], self.lcd[1], self.tight[1], self.screen_grid[1]) = body;
        // Glyphs, the fallback's fit to the capitals and what the threads were drawing ahead are of the old faces.
        self.cache.clear();
        self.half.clear();
        self.folded.clear();
        self.covered.clear();
        self.more.clear();
        self.more_bytes = 0;
        self.fallback = None;
        self.warm = None;
        self.warm_names = None;
        if self.prewarmed {
            self.prewarm();
        }
    }

    /// The embedded Barlow faces, each replaced by an installed one from `fonts_dir()` if it loads; the system's CJK
    /// font behind them (`text_fallback::path`, opened when a letter first needs it).
    pub fn new() -> Self {
        let installed = |name: &str| {
            let bytes = std::fs::read(fonts_dir().join(name)).ok()?;
            Font::from_bytes(bytes, FontSettings::default()).map_err(|e| eprintln!("fonts/{name}: {e}, using the built-in one")).ok().map(Arc::new)
        };
        let (title, body) = (installed("title.ttf"), installed("body.ttf"));
        let themed = [title.is_some(), body.is_some()];
        let (title, body) = match (title, body) {
            (Some(t), Some(b)) => (t, b),
            (t, b) => {
                let (emb_t, emb_b) = Self::embedded_barlow();
                (t.unwrap_or_else(|| Arc::clone(emb_t)), b.unwrap_or_else(|| Arc::clone(emb_b)))
            }
        };
        let mut text = Self::with_arc_faces(title, body, themed, crate::text_fallback::path());
        text.sync();
        text
    }

    /// The same faces with `path` as the fallback font instead (`None`: none): for the tests.
    pub fn with_fallback(mut self, path: Option<PathBuf>) -> Self {
        self.fallback_path = path;
        self.fallback = None;
        self.cache.clear();
        self.half.clear();
        self.folded.clear();
        self.covered.clear();
        self.more.clear();
        self.more_bytes = 0;
        self
    }

    /// The same faces as on a card without the Chinese font files (`text_fallback::cjk`): ideographs and kana only from
    /// the fallback font, else in Latin letters or left out (`latinise`). For the tests.
    pub fn without_own_cjk(mut self) -> Self {
        self.own_cjk = false;
        let path = self.fallback_path.clone();
        self.with_fallback(path)
    }

    fn glyph(&mut self, face: Face, px: u32, ch: char) -> &Glyph {
        self.sync();
        self.glyph_synced(face, px, ch)
    }

    fn glyph_synced(&mut self, face: Face, px: u32, ch: char) -> &Glyph {
        let key = (face, px, ch);
        // The fallback glyphs passed their share (with the one drawn last): they go, and are drawn again as needed.
        if self.more_bytes > self.fallback_cap {
            self.drop_fallback_glyphs();
        }
        // A glyph the cache lacks: first see whether the threads of `prewarm` and `prewarm_names` have drawn it already.
        if (self.warm.is_some() || self.warm_names.is_some()) && !self.cache.contains_key(&key) {
            self.take_warm();
        }
        // One lookup for a glyph in the cache, as before the fallback font; the fields apart for the one that isn't.
        let Text { cache, title, body, scale, grid, lcd, tight, screen_grid, step, base, narrow_lazy, fallback_path, fallback, more, more_bytes, drawn, own_cjk, cjk_ja, .. } = self;
        cache.entry(key).or_insert_with(|| {
            *drawn += 1;
            let (font, k, g, l, t, n) = match face {
                Face::Title => (&**title, scale[0], grid[0], lcd[0], tight[0], screen_grid[0].then_some(*step)),
                Face::Body => (&**body, scale[1], grid[1], lcd[1], tight[1], screen_grid[1].then_some(*step)),
                Face::Narrow => {
                    let f: &Font = match narrow_lazy {
                        Some(cell) => cell.get_or_init(|| Arc::new(Font::from_bytes(font_style::BARLOW_TITLE, FontSettings::default()).expect("embedded font"))),
                        None => &base[0],
                    };
                    (f, 1.0, 0.0, false, false, None)
                }
            };
            // The PlayStation-style shapes of the hints (`button_prompts`): drawn, at the face's cap height.
            if let Some(glyph) = crate::button_prompts::raster(ch, px, font.metrics('H', px as f32 * k).height as f32) {
                return glyph;
            }
            // A letter the face lacks: Korean or Chinese from the fonts pocket-ui ships, else the system's CJK font's, if it has one.
            if font.lookup_glyph_index(ch) == 0 && ch != '?' {
                let korean = shipped_glyph(font, k, g, n, *step, title, body, *scale, face.slot(), px, ch, *own_cjk, *cjk_ja);
                if let Some(glyph) = korean.or_else(|| fallback_glyph(fallback, fallback_path.as_deref(), title, body, *scale, face, px, ch)) {
                    *more_bytes += glyph_bytes(&glyph);
                    more.push(key);
                    return glyph;
                }
            }
            raster(font, k, g, l, Pixels { tight: t, screen_grid: n.is_some() }, *step, &base[face.slot()], ch, px)
        })
    }

    fn face(&self, face: Face) -> &Font {
        match face {
            Face::Title => &self.title,
            Face::Body => &self.body,
            Face::Narrow => match &self.narrow_lazy {
                Some(cell) => cell.get_or_init(|| Arc::new(Font::from_bytes(font_style::BARLOW_TITLE, FontSettings::default()).expect("embedded font"))),
                None => &self.base[0],
            },
        }
    }

    /// Drops the fallback glyphs from the cache.
    fn drop_fallback_glyphs(&mut self) {
        for key in self.more.drain(..) {
            self.cache.remove(&key);
        }
        self.half.clear();
        self.more_bytes = 0;
    }

    /// Releases the lazily parsed `Face::Narrow` font (Barlow Condensed SemiBold) and its cached glyphs so a
    /// low-RAM handheld can reclaim ~1.5 MiB when spines are not actively being rendered. Subsequent `Face::Narrow`
    /// calls re-parse it lazily with identical output.
    pub fn forget_narrow(&mut self) {
        if let Some(cell) = &mut self.narrow_lazy {
            let _ = cell.take();
        }
        self.cache.retain(|k, _| k.0 != Face::Narrow);
        self.half.retain(|(k, _), _| k.0 != Face::Narrow);
    }

    /// How many bytes the fallback glyphs take (`FALLBACK_BYTES` and at most one glyph more), and how many there are.
    pub fn fallback_cache(&self) -> (usize, usize) {
        (self.more_bytes, self.more.len())
    }

    /// Takes in what the `prewarm` and `prewarm_names` threads have drawn, if they are done; the cache keeps what it
    /// has.
    fn take_warm(&mut self) {
        if let Some(rx) = &self.warm {
            match rx.try_recv() {
                Ok(glyphs) => {
                    self.cache.reserve(glyphs.len());
                    for (key, glyph) in glyphs {
                        self.cache.entry(key).or_insert(glyph);
                    }
                    self.warm = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.warm = None,
            }
        }
        if let Some(rx) = &self.warm_names {
            match rx.try_recv() {
                Ok(glyphs) => {
                    self.take_names(glyphs);
                    self.warm_names = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => self.warm_names = None,
            }
        }
    }

    /// The fallback glyphs `prewarm_names` drew, as far as `FALLBACK_BYTES` leaves room.
    fn take_names(&mut self, glyphs: Vec<(Key, Glyph)>) {
        for (key, glyph) in glyphs {
            if self.cache.contains_key(&key) {
                continue;
            }
            let bytes = glyph_bytes(&glyph);
            if self.more_bytes + bytes > self.fallback_cap {
                break;
            }
            self.more_bytes += bytes;
            self.more.push(key);
            self.cache.insert(key, glyph);
        }
    }

    /// How many strings have run the German table's patterns (their first sight, `i18n::Cache`).
    pub fn pattern_runs(&self) -> usize {
        self.tr.patterns_run()
    }

    /// The first strings that ran them (`i18n::Cache::pattern_log`).
    pub fn pattern_log(&self) -> Vec<String> {
        self.tr.pattern_log().iter().map(|s| s.to_string()).collect()
    }

    /// Waits (at most 5 s) for the thread of `prewarm` and takes in what it drew: for the benchmark and the tests,
    /// which want the state of a pocket-ui that has been running for a moment.
    pub fn finish_prewarm(&mut self) {
        if let Some(rx) = &self.warm {
            if let Ok(glyphs) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
                for (key, glyph) in glyphs {
                    self.cache.entry(key).or_insert(glyph);
                }
            }
            self.warm = None;
        }
        if let Some(rx) = self.warm_names.take() {
            if let Ok(glyphs) = rx.recv_timeout(std::time::Duration::from_secs(5)) {
                self.take_names(glyphs);
            }
        }
    }

    /// Draws the letters of `names` (the library's games) that need the fallback font on a thread of its own, at the
    /// sizes names are painted at (`PREWARM_NAMES`), so that a shelf of Japanese titles finds them in the cache. The
    /// font is opened there, not in a frame. Only names that are not plain ASCII are looked at (copied here, the rest
    /// on the thread); a library without such names starts no thread and never opens the font. Called once the first
    /// frame is on screen and when the library changes; a thread still at work is left to finish.
    pub fn prewarm_names<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        // The language first: the thread draws in the letter forms this Text paints in.
        self.sync();
        if self.warm_names.is_some() {
            // Done by now? Its glyphs are taken in; else it is left to finish.
            self.take_warm();
            if self.warm_names.is_some() {
                return;
            }
        }
        let path = self.fallback_path.clone();
        let (own_cjk, cjk_ja) = (self.own_cjk, self.cjk_ja);
        let names: Vec<String> = names.into_iter().filter(|n| !n.is_ascii()).map(str::to_string).collect();
        // Without the system's CJK font only names with letters of the shipped fonts have any to draw ahead (`shipped_glyph`).
        if names.is_empty() || path.is_none() && !names.iter().any(|n| n.chars().any(|c| crate::text_fallback::korean_has(c) || own_cjk && crate::text_fallback::cjk_has(c))) {
            return;
        }
        let (title, body, scale, grid, screen_grid, step) = (self.title.clone(), self.body.clone(), self.scale, self.grid, self.screen_grid, self.step);
        // At the sizes they are painted at (`type_scale` is per thread: read here).
        let sizes: Vec<(Face, u32)> = PREWARM_NAMES.iter().flat_map(|(face, sizes)| sizes.iter().map(|px| (*face, crate::type_scale::px(*px)))).collect();
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new().name("glyph-names".into()).spawn(move || {
            let letters = letters_for_fallback(&title, &body, names.iter().map(String::as_str), PREWARM_NAMES_MAX);
            if letters.is_empty() {
                return;
            }
            let font = path.as_deref().and_then(crate::text_fallback::open).map(|font| {
                let fits = fits(&font, &title, &body, scale);
                (font, fits)
            });
            let mut out = Vec::with_capacity(letters.len() * sizes.len());
            for &(face, px) in &sizes {
                let (main, i) = if face == Face::Title { (&title, 0) } else { (&body, 1) };
                for &ch in letters.iter().filter(|&&ch| main.lookup_glyph_index(ch) == 0) {
                    // As `glyph` draws it: Korean and Chinese from the shipped fonts, the rest from the system's.
                    let korean = shipped_glyph(main, scale[i], grid[i], screen_grid[i].then_some(step), step, &title, &body, scale, i, px, ch, own_cjk, cjk_ja);
                    if let Some(glyph) = korean.or_else(|| font.as_ref().and_then(|(font, fits)| font.raster(ch, px, fits[i]))) {
                        out.push(((face, px, ch), glyph));
                    }
                }
            }
            let _ = tx.send(out);
        });
        if spawned.is_ok() {
            self.warm_names = Some(rx);
        }
    }

    /// Draws the glyphs the menus use at their sizes on a thread of its own (`PREWARM`; called once the first frame
    /// is on screen), so that a page seen for the first time (Settings: 70 new glyphs, 3-4 ms on the Mini V2) finds
    /// its letters in the cache instead of drawing them in its frame. The glyphs come out as `glyph` would draw
    /// them; one needed before the thread is done is drawn on the spot as ever.
    pub fn prewarm(&mut self) {
        self.sync();
        self.prewarmed = true;
        if self.warm.is_some() {
            return;
        }
        // The names of the buttons are never translated: their first sight needn't try the patterns.
        for key in ["A", "B", "X", "Y", "L1", "R1", "L2", "R2", "START", "SELECT"] {
            self.tr.is_translated(key);
        }
        let (tx, rx) = mpsc::channel();
        let (title, body, scale, grid, lcd, tight, screen_grid, step, base) = (self.title.clone(), self.body.clone(), self.scale, self.grid, self.lcd, self.tight, self.screen_grid, self.step, self.base.clone());
        // At the sizes they are painted at (Settings → Text size, `type_scale`); a change of size draws them anew.
        let sizes: Vec<(Face, u32)> = PREWARM.iter().flat_map(|(face, sizes)| sizes.iter().map(|px| (*face, crate::type_scale::px(*px)))).collect();
        let spawned = std::thread::Builder::new().name("glyph-prewarm".into()).spawn(move || {
            let mut out: Vec<(Key, Glyph)> = Vec::with_capacity(sizes.len() * 120);
            for (face, px) in sizes {
                let font = if face == Face::Title { &title } else { &body };
                for ch in (' '..='~').chain(PREWARM_MORE.chars()) {
                    out.push(((face, px, ch), raster(font, scale[face as usize], grid[face as usize], lcd[face as usize], Pixels { tight: tight[face as usize], screen_grid: screen_grid[face as usize] }, step, &base[face.slot()], ch, px)));
                }
            }
            let _ = tx.send(out);
        });
        if spawned.is_ok() {
            self.warm = Some(rx);
        }
    }

    /// How many glyphs were drawn when a frame asked for them (not ahead of time by `prewarm`): the benchmark of
    /// Settings' first frame counts the ones that frame had to draw.
    pub fn drawn_on_the_spot(&self) -> usize {
        self.drawn
    }

    /// Whether the face itself (Barlow or a theme's) has a picture for `ch`, not counting the fallback font.
    pub fn has_glyph(&self, face: Face, ch: char) -> bool {
        self.face(face).lookup_glyph_index(ch) != 0
    }

    /// `false`: paint strings as they are, untranslated (the manual's pages, which stay English for now); `true` again
    /// afterwards.
    pub fn set_translate(&mut self, on: bool) {
        self.raw = !on;
    }

    /// `line`, a piece of a game's name laid out on its own (`title_block`), is painted as it is in every language, as the
    /// lines of `wrap` are for a name (`i18n::Cache::name_line`).
    pub fn keep_as_name(&mut self, line: &str) {
        self.tr.name_line(line);
    }

    /// `line` is made of translations by the caller (`settings_values::translated_in_code`): painted as it is, no pattern
    /// of the table is tried on it (`i18n::Cache::keep_as_is`).
    pub fn keep_as_is(&mut self, line: &str) {
        self.tr.keep_as_is(line);
    }

    /// Measure and paint what names another controller's buttons (Controller setup, Test buttons for a connected pad): a
    /// pad's own HOME stays HOME there, where everything else this handheld paints names its pause key
    /// (`i18n::device_text_for`: MENU on an H700). Translation goes on as before.
    pub fn other_pad<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let was = self.other_pad;
        self.other_pad = true;
        let result = f(self);
        self.other_pad = was;
        result
    }

    /// `other_pad` switched on or off for the paints that follow (a page that is all about one controller); the state before.
    pub fn set_other_pad(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.other_pad, on)
    }

    /// Measure and paint a game/system name literally, restoring the caller's language mode.
    /// Keep the scope around both operations: measuring must not consume a one-use name exemption.
    pub fn literal<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let translating = self.translating();
        let naming = self.naming;
        self.naming = true;
        self.set_translate(false);
        let result = f(self);
        self.set_translate(translating);
        self.naming = naming;
        result
    }

    /// Fit a data name for a compact row (metadata choices, related games, management sheets).
    pub fn fit_name(&mut self, face: Face, px: u32, name: &str, width: i32) -> String {
        self.literal(|text| text.fit(face, px, name, width))
    }

    /// Wrap a data name without interpreting words inside it as UI copy.
    pub fn wrap_name(&mut self, face: Face, px: u32, name: &str, width: i32) -> Vec<String> {
        self.literal(|text| text.wrap(face, px, name, width))
    }

    /// A name already fitted/wrapped by its component; never translate the resulting fragments.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_name(&mut self, c: &mut crate::gfx::Canvas, face: Face, px: u32, x: i32, y: i32, colour: u32, name: &str) -> i32 {
        self.literal(|text| text.draw(c, face, px, x, y, colour, name))
    }

    /// The printed name on a carousel card, fitted before it is painted.
    pub fn card_name(&mut self, title: &str, width: i32) -> (u32, Vec<String>) {
        let lines = crate::title_block::name_layout_in(self, Face::Title, 37, title, width, 80);
        // Printed cards use one size for every line. A subtitle may have been
        // fitted smaller than the name; keeping the first size would undo that fit.
        let px = lines.iter().map(|line| line.px).min().unwrap_or(37);
        (px, lines.into_iter().map(|line| line.text).collect())
    }

    /// Whether strings are translated now (`set_translate`).
    pub fn translating(&self) -> bool {
        !self.raw
    }

    /// `s` in the interface's language (`crate::i18n`); a borrowed string or a shared one, never a new allocation
    /// for a string painted in the frame before.
    pub fn translated<'a>(&mut self, s: &'a str) -> crate::i18n::Tr<'a> {
        let t = if self.naming {
            crate::i18n::Tr::Same(s)
        } else {
            let translated = if self.raw { crate::i18n::Tr::Same(s) } else { self.tr.get(s) };
            if crate::i18n::is_name(s) || self.kept.contains(s) || self.other_pad { translated } else { crate::i18n::device_text_for(s, translated) }
        };
        self.drawable(t)
    }

    /// Whether the faces in use (or the fallback font) have a picture for `ch`: what `drawable` asks, once per letter.
    pub fn covers(&mut self, ch: char) -> bool {
        if ch.is_ascii() {
            return true;
        }
        if let Some(known) = self.covered.get(&ch) {
            return *known;
        }
        let own = self.title.lookup_glyph_index(ch) != 0 && self.body.lookup_glyph_index(ch) != 0;
        let has = own || crate::text_fallback::korean_has(ch) || self.own_cjk && crate::text_fallback::cjk_has(ch) || {
            let Text { fallback, fallback_path, title, body, scale, .. } = self;
            fallback.get_or_insert_with(|| open_fallback(fallback_path.as_deref(), title, body, *scale)).as_ref().is_some_and(|(f, _)| f.has(ch))
        };
        self.covered.insert(ch, has);
        has
    }

    /// `t` as the faces can draw it: a Japanese or Korean name without the fallback font in Latin letters, the letters
    /// nothing can say left out, never "?" or an empty box (`latinise::fold`). Strings with only letters of Latin
    /// type (every string of the interface, nearly every name) cost one scan; the others one lookup per frame.
    fn drawable<'a>(&mut self, t: crate::i18n::Tr<'a>) -> crate::i18n::Tr<'a> {
        use crate::i18n::Tr;
        if t.is_ascii() || t.chars().all(|c| !c.is_alphanumeric() && !crate::latinise::is_cjk_mark(c) || (c as u32) < 0x180) {
            return t;
        }
        if let Some(known) = self.folded.get(&*t) {
            return match known {
                Some(done) => Tr::Shared(done.clone()),
                None => t,
            };
        }
        let done = match crate::latinise::fold(&t, &mut |c| self.covers(c)) {
            std::borrow::Cow::Borrowed(_) => None,
            std::borrow::Cow::Owned(own) => Some(Arc::<str>::from(own)),
        };
        // A library of Japanese names fills this up: it starts over rather than grows.
        if self.folded.len() >= 8192 {
            self.folded.clear();
        }
        self.folded.insert(Box::from(&*t), done.clone());
        match done {
            Some(done) => Tr::Shared(done),
            None => t,
        }
    }

    pub fn width(&mut self, face: Face, px: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        let s = self.translated(s);
        self.width_raw(face, px, &s)
    }

    /// The width of `s` without running UI-table translation, while still applying `type_scale` and glyph fallback
    /// (`drawable`): used by `pocket-splash` so LTO does not pull the full 9-language UI tables into the splash binary.
    pub fn width_drawable(&mut self, face: Face, px: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        let s = self.drawable(crate::i18n::Tr::Same(s));
        self.width_raw(face, px, &s)
    }

    /// Draws `s` without running UI-table translation, while still applying `type_scale` and glyph fallback (`drawable`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_drawable(&mut self, c: &mut Canvas, face: Face, px: u32, x: i32, baseline: i32, color: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        let s = self.drawable(crate::i18n::Tr::Same(s));
        self.draw_raw(c, face, px, x, baseline, color, &s)
    }

    /// The width of `s` exactly as given: not translated, and not counted as a string the page shows (the translation
    /// checks list what is shown). For measuring a word of a longer string that is drawn whole.
    pub fn width_plain(&mut self, face: Face, px: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        self.width_raw(face, px, s)
    }

    /// How far `s`'s Korean, Chinese and Japanese letters, and Vietnamese ones with two marks or a hook (ấ, Ắ, ả), reach
    /// above those of Latin text ("Hd") at the same size, in pixels; 0 for a string without them (a single accent, É, is
    /// not counted: the other languages keep every pixel). Hangul and ideographs stand taller than a capital: a line placed close under
    /// another by Latin heights ran into it in Korean (pause menu's save notice under the game's name, Large text,
    /// 22.11.2026). `s` as given, not translated.
    pub fn cjk_rise(&mut self, face: Face, px: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        let mut rise = |ch: char| {
            let m = &self.glyph(face, px, ch).0;
            m.height as i32 + m.ymin
        };
        let latin = rise('H').max(rise('d'));
        s.chars().filter(|ch| crate::text_fallback::is_korean(*ch) || crate::text_fallback::is_cjk(*ch) || stacked_marks(*ch)).map(&mut rise).max().map_or(0, |k| (k - latin).max(0))
    }

    /// The most any of `lines` reaches above Latin text (`cjk_rise`): what a page that steps lines by Latin heights adds
    /// to its step, so a line of hangul, hanzi or stacked Vietnamese marks never runs into the one above; 0 for Latin.
    pub fn tall_extra<S: AsRef<str>>(&mut self, face: Face, px: u32, lines: &[S]) -> i32 {
        lines.iter().map(|l| self.cjk_rise(face, px, l.as_ref())).max().unwrap_or(0)
    }

    /// The baseline distance from a small label `over` to the line `under` drawn below it (both `(face, px, text)`, as
    /// shown: translated by the caller, as for `cjk_rise`): the layout's own `design` step plus `under`'s `cjk_rise`, or more when the
    /// label's lowest ink and the line's highest ink would touch or overlap: then `air` pixels apart. A panel's "Status" over its
    /// state set the step by Latin heights; on the 720x720 square's page (`type_scale::SQUARE_PAGE`) at Large text the
    /// hanzi, hangul and Vietnamese marks under "状态", "상태", "Trạng thái" ran into "关", "꺼짐", "Tắt" (02.12.2026).
    pub fn step_under(&mut self, (fa, pa, over): (Face, u32, &str), (fb, pb, under): (Face, u32, &str), design: i32, air: i32) -> i32 {
        let rise = self.cjk_rise(fb, pb, under);
        let (below, above) = (self.ink_below(fa, pa, over), self.ink_above(fb, pb, under));
        // Where the ink already clears, the design's step stays (the Latin layouts don't move); else `air` between them.
        if design + rise > below + above { design + rise } else { below + above + air }
    }

    /// The step from each of `lines` (one paragraph, all `face` at `px`, as shown) to the next: the page's own `design`
    /// step wherever one line's ink below its baseline and the next one's above it clear each other, else 4 px between
    /// them. Lines stepped by a fixed design distance ran into each other where the type grows past the design (the
    /// 720x720 square's page at Large text: hanzi, hangul, kana and Vietnamese marks, 02.12.2026); Latin layouts and the
    /// sizes the design was made for keep their step.
    pub fn line_step<S: AsRef<str>>(&mut self, face: Face, px: u32, lines: &[S], design: i32) -> i32 {
        // One line has no step to keep; else each line measured once: its reach above and below, then pair by pair.
        if lines.len() < 2 {
            return design;
        }
        let ink: Vec<(i32, i32)> = lines.iter().map(|l| (self.ink_above(face, px, l.as_ref()), self.ink_below(face, px, l.as_ref()))).collect();
        ink.windows(2).map(|w| w[0].1 + w[1].0).filter(|need| *need >= design).map(|need| need + 4).fold(design, i32::max)
    }

    /// How much lower than its `design` distance under `over` the line `under` has to stand so their ink keeps 4 px
    /// apart (both `(face, px, text)` as shown); 0 where it already clears (`line_step`'s rule for two different faces:
    /// a heading over its first line).
    /// Both measured as painted, in the language in use (`translated`): "Étagère", "Änderungen", Vietnamese marks and
    /// hanzi reach higher than the English line (Large on the 720x720 square, 06.12.2026).
    pub fn lower_under(&mut self, (fa, pa, over): (Face, u32, &str), (fb, pb, under): (Face, u32, &str), design: i32) -> i32 {
        let (over, under) = (self.translated(over).to_string(), self.translated(under).to_string());
        let need = self.ink_below(fa, pa, &over) + self.ink_above(fb, pb, &under);
        if need >= design { need + 4 - design } else { 0 }
    }

    /// `lower_under` for a name painted as it is (`literal`: a system's own name over its translated headline): `over`
    /// measured as given, `under` in the language in use.
    pub fn lower_under_name(&mut self, (fa, pa, over): (Face, u32, &str), (fb, pb, under): (Face, u32, &str), design: i32) -> i32 {
        let under = self.translated(under).to_string();
        let need = self.ink_below(fa, pa, over) + self.ink_above(fb, pb, &under);
        if need >= design { need + 4 - design } else { 0 }
    }

    /// How far `s`'s ink reaches below its baseline at `px` (as painted, `type_scale::px`); `s` as given.
    fn ink_below(&mut self, face: Face, px: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        s.chars().filter(|c| !c.is_whitespace()).map(|ch| -self.glyph(face, px, ch).0.ymin).max().unwrap_or(0).max(0)
    }

    /// How far `s`'s ink reaches above its baseline at `px` (as painted), `s` as given (a fitted or translated line):
    /// for a line that must stay below an edge.
    pub fn ink_top(&mut self, face: Face, px: u32, s: &str) -> i32 {
        self.ink_above(face, px, s)
    }

    /// How far `s`'s ink reaches above its baseline at `px` (as painted, `type_scale::px`); `s` as given.
    fn ink_above(&mut self, face: Face, px: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        s.chars()
            .filter(|c| !c.is_whitespace())
            .map(|ch| {
                let m = &self.glyph(face, px, ch).0;
                m.height as i32 + m.ymin
            })
            .max()
            .unwrap_or(0)
            .max(0)
    }

    fn width_raw(&mut self, face: Face, px: u32, s: &str) -> i32 {
        self.sync();
        s.chars().map(|ch| self.glyph_synced(face, px, ch).0.advance_width).sum::<f32>().round() as i32
    }

    /// Draws `s` with its baseline at `baseline`; returns the advance width.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(&mut self, c: &mut Canvas, face: Face, px: u32, x: i32, baseline: i32, color: u32, s: &str) -> i32 {
        let px = crate::type_scale::px(px);
        let tr = self.translated(s);
        let w = self.draw_raw(c, face, px, x, baseline, color, &tr);
        // For the German snapshot checks (`i18n::note_overflow`; nothing is written unless they run).
        // A string that starts past the edge is a card waiting off the picture, not a cut one.
        if x < c.w && x + w > c.w {
            crate::i18n::note_overflow(s);
        }
        w
    }

    /// [`Text::draw`] for a secret on the screen (the one-time code of a download address): painted exactly as `shown`,
    /// but every record of what was painted (`POCKETUI_VISIBLE_TEXT`, the text boxes, the navigation probe, the
    /// overflow notes) gets `logged` instead, so the secret never lands in a file. Not translated.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_private(&mut self, c: &mut Canvas, face: Face, px: u32, x: i32, baseline: i32, color: u32, shown: &str, logged: &str) -> i32 {
        let px = crate::type_scale::px(px);
        boxes::log_as(Some(logged));
        let w = self.draw_raw(c, face, px, x, baseline, color, shown);
        boxes::log_as(None);
        if x < c.w && x + w > c.w {
            crate::i18n::note_overflow(logged);
        }
        w
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_raw(&mut self, c: &mut Canvas, face: Face, px: u32, x: i32, baseline: i32, color: u32, s: &str) -> i32 {
        if !self.broken.is_empty() && self.broken.contains(s) {
            crate::i18n::note_broken(s);
        }
        // A pixel face whose font pixel is a whole multiple of `step` (Departure Mono, `Alt::screen_grid`, Pixelify Sans
        // at even canvas steps such as 2x = 4 canvas px on 640x480) starts on the screen's grid so every font pixel fills
        // whole screen pixels without half-grey edge halos; Departure Mono's half step (`on_screen_grid`) starts there
        // too, so its letters' edges fall alike wherever a line is drawn.
        self.sync();
        let (scale, grid, screen_grid) = match face {
            Face::Title => (self.scale[0], self.grid[0], self.screen_grid[0]),
            Face::Body => (self.scale[1], self.grid[1], self.screen_grid[1]),
            Face::Narrow => (1.0, 0.0, false),
        };
        let align_screen = self.step > 1
            && grid > 0.0
            && (screen_grid || {
                let n = (on_grid(px as f32 * scale, grid) * grid).round().max(1.0) as u32;
                n >= self.step * 2 && n % self.step == 0
            });
        let step = if align_screen { self.step.max(1) as i32 } else { 1 };
        let (x, baseline) = (x - x.rem_euclid(step), baseline - baseline.rem_euclid(step));
        let mut pen = x as f32;
        let mut ink = boxes::Ink::new(boxes::on());
        for ch in s.chars() {
            let (m, bitmap) = self.glyph_synced(face, px, ch);
            let gx = pen.round() as i32 + m.xmin;
            let gy = baseline - m.height as i32 - m.ymin;
            ink.add(gx, gy, m.width as i32, m.height as i32);
            if c.n() != 1 {
                // Painted natively at 2:1: the glyph at half size for where it falls in a screen pixel, from the cache.
                let (width, height, advance) = (m.width, m.height, m.advance_width);
                if width > 0 && height > 0 {
                    let (sx, sy, fx, fy) = c.cell(gx, gy);
                    let key = ((face, px, ch), fx | fy << 1);
                    let Text { cache, half, .. } = self;
                    let (w2, h2, mask) = half.entry(key).or_insert_with(|| {
                        let (_, bitmap) = &cache[&key.0];
                        crate::gfx::half_mask(bitmap, width, height, fx, fy)
                    });
                    c.mask_screen(sx, sy, *w2, *h2, mask, color);
                }
                pen += advance;
                continue;
            }
            if m.width > 0 && gx >= 0 && gy >= 0 && gx + m.width as i32 <= c.w && gy + m.height as i32 <= c.h {
                // Inside the picture, the usual case: rows of the picture, no bounds test per pixel, and a fully
                // covered pixel is the colour itself (`mix` at 255 gives exactly that).
                let (w, plain) = (c.w as usize, color & 0xff_ffff);
                for (row, cover) in bitmap.chunks_exact(m.width).enumerate() {
                    let at = (gy as usize + row) * w + gx as usize;
                    for (px, &a) in c.pixels_mut()[at..at + m.width].iter_mut().zip(cover) {
                        match a {
                            0 => {}
                            255 => *px = plain,
                            a => *px = crate::gfx::mix(*px, color, a as u32),
                        }
                    }
                }
            } else {
                for row in 0..m.height {
                    for col in 0..m.width {
                        let a = bitmap[row * m.width + col];
                        if a > 0 {
                            c.blend(gx + col as i32, gy + row as i32, color, a);
                        }
                    }
                }
            }
            pen += m.advance_width;
        }
        ink.record(c, s);
        boxes::note_px(px, s);
        (pen - x as f32).round() as i32
    }

    /// Like `draw`, but only between `clip.0` and `clip.1`; within `fade.0` / `fade.1` pixels of the
    /// left / right edge the text fades out (0 = a hard edge). For scrolling titles (`marquee`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_clipped(&mut self, c: &mut Canvas, face: Face, px: u32, x: f32, baseline: i32, color: u32, s: &str, clip: (i32, i32), fade: (i32, i32)) {
        let px = crate::type_scale::px(px);
        let s = self.translated(s);
        self.sync();
        let mut pen = x;
        let scaled = c.n() != 1;
        let mut faded: Vec<u8> = Vec::new();
        for ch in s.chars() {
            let (m, bitmap) = self.glyph_synced(face, px, ch);
            let gx = pen.round() as i32 + m.xmin;
            pen += m.advance_width;
            if gx + m.width as i32 <= clip.0 || gx >= clip.1 {
                continue;
            }
            let gy = baseline - m.height as i32 - m.ymin;
            // Painted natively (`gfx::Canvas::screen`): the cut and faded glyph as one mask, averaged per screen pixel.
            if scaled {
                faded.clear();
                faded.resize(m.width * m.height, 0);
            }
            for col in 0..m.width {
                let cx = gx + col as i32;
                if cx < clip.0 || cx >= clip.1 {
                    continue;
                }
                let edge = |d: i32, f: i32| if f > 0 { (d * 255 / f).clamp(0, 255) } else { 255 };
                let k = edge(cx - clip.0, fade.0).min(edge(clip.1 - 1 - cx, fade.1)) as u32;
                for row in 0..m.height {
                    let v = bitmap[row * m.width + col] as u32 * k;
                    let a = (v + 1 + (v >> 8)) >> 8;
                    if scaled {
                        faded[row * m.width + col] = a as u8;
                    } else if a > 0 {
                        c.blend(cx, gy + row as i32, color, a as u8);
                    }
                }
            }
            if scaled {
                c.mask(gx, gy, m.width, m.height, &faded, color);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_right(&mut self, c: &mut Canvas, face: Face, px: u32, right: i32, baseline: i32, color: u32, s: &str) {
        let px = crate::type_scale::px(px);
        let s = self.translated(s);
        let w = self.width_raw(face, px, &s);
        self.draw_raw(c, face, px, right - w, baseline, color, &s);
    }

    /// Breaks `s` into lines no wider than `max` pixels, at spaces.
    pub fn wrap(&mut self, face: Face, px: u32, s: &str, max: i32) -> Vec<String> {
        self.wrap_with(face, px, s, max, false)
    }

    /// `wrap` for sentences (explanations, notes, dialogs): a last line of one word takes the word before it along,
    /// when the two fit ("an ist.", not "ist." alone under a paragraph; the size sweep found them under German
    /// explanations). Not for titles and names, whose first line is the better one when it is longer ("Game Boy"
    /// over "Advance").
    pub fn wrap_prose(&mut self, face: Face, px: u32, s: &str, max: i32) -> Vec<String> {
        self.wrap_with(face, px, s, max, true)
    }

    fn wrap_with(&mut self, face: Face, px: u32, s: &str, max: i32, no_widow: bool) -> Vec<String> {
        let lines = self.wrap_lines(face, px, s, max, no_widow);
        self.keep_lines_of(s, &lines);
        lines
    }

    /// `lines` are `english` as laid out for painting (here, or by the caller: `kit::footer_lines`). A Pocket Sync line's
    /// pieces keep their words when painted; a piece of any other line is worded for this handheld as before.
    pub(crate) fn keep_lines_of(&mut self, english: &str, lines: &[String]) {
        if crate::i18n::sync_line(english) {
            self.keep(lines);
        }
    }

    /// `s`'s lines keep their words when painted (`kept`).
    fn keep(&mut self, lines: &[String]) {
        if self.kept.len() > 256 {
            self.kept.clear();
        }
        self.kept.extend(lines.iter().cloned());
    }

    fn wrap_lines(&mut self, face: Face, px: u32, s: &str, max: i32, no_widow: bool) -> Vec<String> {
        let px = crate::type_scale::px(px);
        // A game's name stays as it is in pieces too: "Sonic Adventure" on two lines isn't "Sonic" and the word "Adventure".
        let name = !self.raw && crate::i18n::is_name(s);
        let s = self.translated(s);
        let translated = !self.raw && !matches!(s, crate::i18n::Tr::Same(_));
        let mut lines: Vec<String> = Vec::new();
        // What stood between each line and the one before it in `s`: a space between words, nothing between hanzi.
        let mut starts: Vec<&'static str> = Vec::new();
        let mut line = String::new();
        let mut start = "";
        for (glue, word) in line_units(&s) {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line}{glue}{word}") };
            if self.width_raw(face, px, &candidate) <= max {
                if line.is_empty() {
                    start = glue;
                }
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                starts.push(start);
            }
            start = glue;
            // A word wider than the line on its own (a folder's path, larger text) is broken into pieces that fit,
            // after a "/", ".", "-" or "_" where it has one; only then is it measured alone.
            let mut pieces = self.pieces(face, px, word, max);
            line = pieces.pop().unwrap_or_default();
            for piece in pieces {
                lines.push(piece);
                starts.push(std::mem::replace(&mut start, ""));
            }
        }
        if !line.is_empty() {
            lines.push(line);
            starts.push(start);
        }
        // A last line of one unit (`line_units`: a word, or one hanzi) takes the unit before it along, joined as it was in
        // `s`. Chinese is many units without a space: "新连接。" is no widow, and the line before it is never split at a
        // space far back (24.11.2026: "最近玩 self-hosted" stood alone over the rest of a Chinese sentence).
        if let (true, [.., prev, last]) = (no_widow, lines.as_mut_slice()) {
            if line_units(last).len() == 1 {
                let units = line_units(prev);
                if let [_, .., (glue, word)] = units.as_slice() {
                    let joined = format!("{word}{}{last}", starts.last().copied().unwrap_or(" "));
                    if self.width_raw(face, px, &joined) <= max {
                        let head = prev[..prev.len() - word.len() - glue.len()].to_string();
                        *prev = head;
                        *last = joined;
                    }
                }
            }
        }
        // Lines of a translation are translated already when they are painted.
        if name {
            for l in &lines {
                self.tr.name_line(l);
            }
        } else if translated {
            for l in &lines {
                self.tr.is_translated(l);
            }
        }
        lines
    }

    /// `word` as it is when it fits into `max` pixels, else in pieces that do (`wrap`).
    fn pieces(&mut self, face: Face, px: u32, word: &str, max: i32) -> Vec<String> {
        if self.width_raw(face, px, word) <= max {
            return vec![word.to_string()];
        }
        let mut out = Vec::new();
        let mut piece = String::new();
        let mut torn = false;
        for ch in word.chars() {
            let mut next = piece.clone();
            next.push(ch);
            if self.width_raw(face, px, &next) <= max || piece.is_empty() {
                piece = next;
                continue;
            }
            // Cut after the last break mark in the piece, or here when it has none.
            let cut = piece.rfind(['/', '.', '-', '_']).map(|i| i + 1).filter(|i| *i < piece.len()).unwrap_or(piece.len());
            if cut == piece.len() && word.chars().all(char::is_alphanumeric) && crate::i18n::recording() && self.broken.len() < 512 {
                self.broken.insert(piece.clone());
            }
            torn |= cut == piece.len();
            let mut rest = piece.split_off(cut);
            // A name's mark goes with the "Pocket" it keeps (`i18n::keep_name`), never alone at a line's end.
            if piece.ends_with(crate::i18n::NAME_MARK) && piece.chars().count() > 1 {
                piece.pop();
                rest.insert(0, crate::i18n::NAME_MARK);
            }
            out.push(std::mem::replace(&mut piece, rest));
            piece.push(ch);
        }
        if !piece.is_empty() {
            out.push(piece);
        }
        // A short word torn in the middle is a column with no room (a price down a strip one letter wide), not a path
        // that is too long: if its pieces are then painted, the size sweep reports it (`boxes`, `W`).
        if torn && word.chars().count() <= boxes::SHORT_WORD {
            boxes::broken_word(word, &out);
        }
        out
    }

    /// `wrap`, but at most `lines` lines: when there are more, the last one shown ends with "…" (a paragraph given
    /// only the room above the hints, with larger text). None when `lines` is 0.
    pub fn wrap_at_most(&mut self, face: Face, px: u32, s: &str, max: i32, lines: usize) -> Vec<String> {
        self.wrap_at_most_with(face, px, s, max, lines, false)
    }

    /// `wrap_at_most` for sentences (`wrap_prose`).
    pub fn wrap_prose_at_most(&mut self, face: Face, px: u32, s: &str, max: i32, lines: usize) -> Vec<String> {
        self.wrap_at_most_with(face, px, s, max, lines, true)
    }

    fn wrap_at_most_with(&mut self, face: Face, px: u32, s: &str, max: i32, lines: usize, no_widow: bool) -> Vec<String> {
        let mut all = self.wrap_with(face, px, s, max, no_widow);
        if all.len() > lines {
            all.truncate(lines);
            if let Some(last) = all.last_mut() {
                // Measured as it is painted: the lines are in the interface's language and this handheld's words already.
                let (raw, naming) = (self.raw, self.naming);
                (self.raw, self.naming) = (true, true);
                // Whole words: the last ones go until "… " fits ("Choose which to keep." never ends "Choose whic…").
                let words: Vec<String> = last.split(' ').map(str::to_string).collect();
                let mut shown = None;
                for n in (1..=words.len()).rev() {
                    let candidate = format!("{} …", words[..n].join(" "));
                    if self.fit(face, px, &candidate, max) == candidate {
                        shown = Some(candidate);
                        break;
                    }
                }
                *last = shown.unwrap_or_else(|| {
                    // One word wider than the room: cut inside it, as before.
                    let cut = self.fit(face, px, &format!("{last} …"), max);
                    if cut.ends_with('…') { cut } else { format!("{cut}…") }
                });
                (self.raw, self.naming) = (raw, naming);
            }
            self.keep_lines_of(s, &all);
        }
        all
    }

    /// `s` wrapped to `max` pixels from the baseline `y` on, `step` apart, as many lines as have their baseline above
    /// `bottom` (the last one shown ends with "…" when that is not all of them); returns the baseline after the last.
    #[allow(clippy::too_many_arguments)]
    pub fn paragraph(&mut self, c: &mut Canvas, face: Face, px: u32, (x, mut y): (i32, i32), max: i32, step: i32, bottom: i32, color: u32, s: &str) -> i32 {
        let room = if y > bottom { 0 } else { ((bottom - y) / step.max(1) + 1) as usize };
        for line in self.wrap_at_most(face, px, s, max, room) {
            self.draw(c, face, px, x, y, color, &line);
            y += step;
        }
        y
    }

    /// A folder's path in `max` pixels with its distinguishing end kept: whole when it fits, else the front dropped
    /// part by part ("/storage/user/roms/gb" becomes "…/roms/gb", then "…/gb"), and only a last part wider than the
    /// room is cut with "…" like `fit` does. (A path cut at its end read "/storage/newu…" for every system.)
    pub fn fit_path(&mut self, face: Face, px: u32, path: &str, max: i32) -> String {
        let whole = self.fit(face, px, path, max);
        if !whole.ends_with('…') {
            return whole;
        }
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for from in 1..parts.len() {
            let shown = format!("…/{}", parts[from..].join("/"));
            if self.fit(face, px, &shown, max) == shown {
                return shown;
            }
        }
        match parts.last() {
            Some(last) => self.fit(face, px, last, max),
            None => whole,
        }
    }

    /// The size for `title` from `px` down to `least` (in steps of 2) at which every word of it fits into `max` pixels
    /// on its own, so that `wrap` breaks it between words, never inside one ("PlayStatio / n Portable" in the wider
    /// Pixel font at Large text); `least` when none does.
    pub fn title_px(&mut self, face: Face, px: u32, title: &str, max: i32, least: u32) -> u32 {
        let mut size = px;
        while size > least && !self.words_fit(face, size, title, max) {
            size = size.saturating_sub(2).max(least);
        }
        size
    }

    /// Whether every word of `s` (as the interface's language has it; in Chinese every letter, `line_units`) fits into
    /// `max` pixels at `px` on its own, so that `wrap` breaks it only between words.
    pub fn words_fit(&mut self, face: Face, px: u32, s: &str, max: i32) -> bool {
        let scaled = crate::type_scale::px(px);
        let s = self.translated(s).to_string();
        let fits = line_units(&s).iter().all(|(_, w)| self.width_raw(face, scaled, w) <= max);
        fits
    }

    /// A title in at most two lines of `max` pixels (a long one's second line ends with "…"), for a card whose name
    /// is cut on one line ("Game Boy Adv…").
    pub fn title_lines(&mut self, face: Face, px: u32, title: &str, max: i32) -> Vec<String> {
        self.wrap_at_most(face, px, title, max, 2)
    }

    /// `english` in the first of `sizes` (largest first) it fits into `max` pixels with; in the last one cut short with "…"
    /// when none does. Layout before cutting: a line a little smaller reads better than one that ends in "…". Returns the
    /// size to draw it in and the text.
    pub fn fit_sizes(&mut self, face: Face, sizes: &[u32], english: &str, max: i32) -> (u32, String) {
        let last = *sizes.last().expect("at least one size");
        let px = sizes.iter().copied().find(|&px| self.width(face, px, english) <= max).unwrap_or(last);
        (px, self.fit(face, px, english, max))
    }

    /// Shortens `s` with an ellipsis until it fits into `max` pixels.
    pub fn fit(&mut self, face: Face, px: u32, english: &str, max: i32) -> String {
        let fitted = self.fit_line(face, px, english, max);
        self.keep_lines_of(english, std::slice::from_ref(&fitted));
        fitted
    }

    fn fit_line(&mut self, face: Face, px: u32, english: &str, max: i32) -> String {
        let px = crate::type_scale::px(px);
        let s = self.translated(english);
        // What comes back of a translation is translated already when it is painted (`i18n::Cache::is_translated`).
        let translated = !self.raw && !matches!(s, crate::i18n::Tr::Same(_));
        if self.width_raw(face, px, &s) <= max {
            let whole = s.to_string();
            if translated {
                self.tr.is_translated(&whole);
            }
            return whole;
        }
        // For the German snapshot checks: cut short here (`i18n::note_cut`; nothing is written unless they run).
        crate::i18n::note_cut(english);
        let mut chars: Vec<char> = s.chars().collect();
        // A sentence ("Choose which to keep.") is cut between words; a name ("Kirby - Nightmare in Dream Land") where it ends.
        let sentence = boxes::is_sentence(&s);
        while !chars.is_empty() {
            chars.pop();
            let mut candidate: String = chars.iter().collect::<String>().trim_end().to_string() + "…";
            if self.width_raw(face, px, &candidate) <= max {
                let in_word = chars.last().is_some_and(|c| !c.is_whitespace()) && s.chars().nth(chars.len()).is_some_and(|c| !c.is_whitespace());
                if in_word && sentence {
                    // Back to the end of the last whole word, when there is one.
                    if let Some(space) = chars.iter().rposition(|c| *c == ' ') {
                        let whole: String = chars[..space].iter().collect::<String>().trim_end().to_string();
                        if !whole.is_empty() {
                            candidate = whole + "…";
                            if translated {
                                self.tr.is_translated(&candidate);
                            }
                            return candidate;
                        }
                    }
                    // One word wider than the room: cut inside it, and the snapshot checks list it (`W`).
                    boxes::broken_word(&candidate, &[candidate.clone()]);
                }
                if translated {
                    self.tr.is_translated(&candidate);
                }
                return candidate;
            }
        }
        String::new()
    }
}

/// `POCKETUI_TEXT_BOXES=<file>`: for the snapshot checks of Settings → Text size (tests/text_size.rs), where each
/// string of a picture was painted, so that text running into other text or off the picture is found by measuring
/// rather than by eye. Off (one test of a `OnceLock` per string) unless the variable is set.
pub mod boxes {
    use std::sync::{Mutex, OnceLock};

    use crate::gfx::Canvas;

    /// (x0, y0, x1, y1).
    type Rect = (i32, i32, i32, i32);

    /// A painted string: the address of its canvas's first pixel, the canvas's width, its ink in the canvas as far as
    /// the canvas shows it, whether the canvas's left or right edge cut it, the string.
    type Painted = (usize, i32, Rect, bool, String);

    static BATCH_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Where one job of `--snapshot-batch` wants its records; what it leaves out is not written.
    #[derive(Clone, Default)]
    pub struct BatchOutputs {
        pub visible: Option<std::path::PathBuf>,
        pub boxes: Option<std::path::PathBuf>,
        pub metas: Option<std::path::PathBuf>,
        pub titles: Option<std::path::PathBuf>,
        pub probe: Option<std::path::PathBuf>,
    }

    thread_local! {
        static BATCH_OUTPUTS: std::cell::RefCell<Option<BatchOutputs>> = const { std::cell::RefCell::new(None) };
    }

    /// Enables painted-text recording before the first frame when running `--snapshot-batch`.
    pub fn enable_batch() {
        BATCH_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// Sets the record paths of the next render of `--snapshot-batch`.
    pub fn set_batch_outputs(outputs: BatchOutputs) {
        BATCH_ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
        BATCH_OUTPUTS.with(|cell| *cell.borrow_mut() = Some(outputs));
    }

    fn record() -> Option<&'static Mutex<Vec<Painted>>> {
        static REC: OnceLock<Option<Mutex<Vec<Painted>>>> = OnceLock::new();
        REC.get_or_init(|| {
            (BATCH_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
                || ["POCKETUI_TEXT_BOXES", "POCKETUI_VISIBLE_TEXT", "POCKETUI_LAYOUT_AUDIT", "POCKETUI_TITLE_BLOCKS", "POCKETUI_META_LINES", crate::nav_probe::ENV].iter()
                    .any(|key| std::env::var_os(key).is_some_and(|p| !p.is_empty())))
                .then(|| Mutex::new(Vec::new()))
        }).as_ref()
    }

    #[cfg(test)]
    thread_local! {
        static TEST_REC: std::cell::RefCell<Option<Vec<(Rect, bool, String)>>> = const { std::cell::RefCell::new(None) };
    }

    /// Captures every string and ink bounding box actually painted inside `f` on this thread (for unit tests).
    #[cfg(test)]
    pub fn capture_drawn<R>(f: impl FnOnce() -> R) -> (R, Vec<(Rect, bool, String)>) {
        let prev = TEST_REC.with(|cell| cell.borrow_mut().replace(Vec::new()));
        let res = f();
        let captured = TEST_REC.with(|cell| std::mem::replace(&mut *cell.borrow_mut(), prev)).unwrap_or_default();
        (res, captured)
    }

    thread_local! {
        /// What the string being painted is recorded as ([`super::Text::draw_private`]), when not itself.
        static LOG_AS: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    }

    /// From now on on this thread, strings are recorded as `logged` (None: as themselves again).
    pub(super) fn log_as(logged: Option<&str>) {
        LOG_AS.with(|l| *l.borrow_mut() = logged.map(str::to_string));
    }

    pub fn on() -> bool {
        #[cfg(test)]
        if TEST_REC.with(|cell| cell.borrow().is_some()) {
            return true;
        }
        record().is_some()
    }

    /// The ink of one string, glyph by glyph.
    pub struct Ink(Option<(i32, i32, i32, i32)>, bool);

    impl Ink {
        pub fn new(on: bool) -> Self {
            Ink(None, on)
        }

        pub fn add(&mut self, x: i32, y: i32, w: i32, h: i32) {
            if !self.1 || w == 0 || h == 0 {
                return;
            }
            let r = self.0.get_or_insert((x, y, x + w, y + h));
            *r = (r.0.min(x), r.1.min(y), r.2.max(x + w), r.3.max(y + h));
        }

        pub fn record(self, c: &Canvas, s: &str) {
            let Some((x0, y0, x1, y1)) = self.0 else { return };
            // A secret painted with `draw_private` is recorded only as its masked form.
            let logged = LOG_AS.with(|l| l.borrow().clone());
            let s = logged.as_deref().unwrap_or(s);
            // What the canvas shows of it: a list's band cuts its rows at its edges on purpose, and a row that has
            // scrolled out of it is not on the picture. Cut at the left or right edge, it is.
            let (cx0, cy0, cx1, cy1) = (x0.max(0), y0.max(0), x1.min(c.w), y1.min(c.h));
            if cx1 <= cx0 || cy1 <= cy0 {
                return;
            }
            let cut = x0 < -2 || x1 > c.w + 2;
            #[cfg(test)]
            TEST_REC.with(|cell| {
                if let Some(v) = cell.borrow_mut().as_mut() {
                    v.push(((cx0, cy0, cx1, cy1), cut, s.to_string()));
                }
            });
            let Some(rec) = record() else { return };
            if cut_vertically(y0, y1, c.h) {
                if let Ok(mut v) = v_cuts().lock() {
                    v.push((c.id(), c.w, c.h, s.to_string()));
                }
            }
            if let Ok(mut rec) = rec.lock() {
                rec.push((c.id(), c.w, (cx0, cy0, cx1, cy1), cut, s.to_string()));
            }
        }
    }

    /// A sheet or a dialog covers the picture painted so far (dimmed around it): text under it is not read.
    pub fn covered() {
        reset();
    }

    /// An area no other text may run into (a hint bar), recorded as if it were a string called `name`.
    pub fn area(c: &Canvas, (x, y, w, h): (i32, i32, i32, i32), name: &str) {
        let Some(Ok(mut rec)) = record().map(|r| r.lock()) else { return };
        rec.push((c.id(), c.w, (x.max(0), y.max(0), (x + w).min(c.w), (y + h).min(c.h)), false, name.to_string()));
    }

    /// Where the record is now, for `clip_since`.
    pub fn mark() -> usize {
        record().and_then(|r| r.lock().ok()).map_or(0, |r| r.len())
    }

    /// What was painted since `mark` is no string of its own: the soft edge of one painted again over it.
    pub fn forget_since(mark: usize) {
        if let Some(Ok(mut rec)) = record().map(|r| r.lock()) {
            rec.truncate(mark);
        }
    }

    /// What was painted into `c` since `mark` shows only between its rows `y0` and `y1` (a page that puts back what
    /// its lines drew over its edges, the manual's).
    pub fn clip_since(mark: usize, c: &Canvas, y0: i32, y1: i32) {
        let Some(Ok(mut rec)) = record().map(|r| r.lock()) else { return };
        let at = (c.id() / 4) as i64;
        let mut i = mark;
        while i < rec.len() {
            let (p, cw, r, _, _) = &mut rec[i];
            let dy = ((*p / 4) as i64 - at) / c.w.max(1) as i64;
            let (lo, hi) = ((y0 as i64 - dy) as i32, (y1 as i64 - dy) as i32);
            if *cw == c.w {
                r.1 = r.1.max(lo);
                r.3 = r.3.min(hi);
            }
            if r.3 <= r.1 {
                rec.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// What was painted since `mark` is cut by the picture's edge on purpose (the Cards look's neighbours peek in).
    pub fn cut_on_purpose(mark: usize) {
        let Some(Ok(mut rec)) = record().map(|r| r.lock()) else { return };
        for p in rec.iter_mut().skip(mark) {
            p.3 = false;
        }
    }

    /// `(x, y, w, h)` of `c` was painted over (a card over the bottom of the shelf): what was there is not seen.
    pub fn painted_over(c: &Canvas, rect: (i32, i32, i32, i32)) {
        painted_over_or_covered(usize::MAX, c, rect, true);
    }

    /// What was painted before `mark` and lies under `(x, y, w, h)` is not read: an overlay (the letter of a jump)
    /// covers the page there on purpose. What the overlay itself paints (after `mark`) stays.
    pub fn covered_since(mark: usize, c: &Canvas, rect: (i32, i32, i32, i32)) {
        painted_over_or_covered(mark, c, rect, false);
    }

    /// Drops what lies inside `rect` (`inside_only`) or anywhere under it, if it was painted before `mark`.
    fn painted_over_or_covered(mark: usize, c: &Canvas, (x, y, w, h): (i32, i32, i32, i32), inside_only: bool) {
        let Some(Ok(mut rec)) = record().map(|r| r.lock()) else { return };
        let at = (c.id() / 4) as i64;
        let before = mark.min(rec.len());
        let mut i = 0;
        rec.retain(|(p, cw, (x0, y0, x1, y1), _, _)| {
            let seen_before = i < before;
            i += 1;
            if !seen_before || *cw != c.w {
                return true;
            }
            let dy = ((*p / 4) as i64 - at) / c.w as i64;
            let (y0, y1) = (*y0 as i64 + dy, *y1 as i64 + dy);
            if inside_only {
                return !(*x0 >= x && *x1 <= x + w && y0 >= y as i64 && y1 <= (y + h) as i64);
            }
            // Under it at all (the same 2 px as `finish` counts as running into something).
            !(*x1.min(&(x + w)) - x0.max(&x) > 2 && y1.min((y + h) as i64) - y0.max(y as i64) > 2)
        });
    }

    /// What was painted into `from` (`from_w` wide, whole rows) now lies in `to` (`to_w` wide) at the same rows and
    /// `dx` pixels further right: a column copied into the middle of the screen (the binary's `app_column`).
    pub fn moved(from: &[u32], from_w: i32, to: &Canvas, dx: i32) {
        let Some(Ok(mut rec)) = record().map(|r| r.lock()) else { return };
        let (start, end) = (from.as_ptr() as usize, from.as_ptr() as usize + from.len() * 4);
        let to_w = to.w;
        for (at, cw, (x0, _, x1, _), _, _) in rec.iter_mut() {
            if *at < start || *at >= end || *cw != from_w {
                continue;
            }
            let row = (*at - start) / 4 / from_w.max(1) as usize;
            *at = to.id() + row * to_w as usize * 4;
            *cw = to_w;
            *x0 += dx;
            *x1 += dx;
        }
    }

    /// The pixel size `s` was painted at, for the layout audit's `S` (only while a record is on).
    pub fn note_px(px: u32, s: &str) {
        if !on() {
            return;
        }
        if let Ok(mut v) = sizes().lock() {
            if v.len() < 20_000 && !v.iter().any(|(p, t)| *p == px && t == s) {
                v.push((px, s.to_string()));
            }
        }
    }

    /// Words of three or more letters painted smaller than `below` pixels since the last `reset` (needs a record on):
    /// the phone-format sweeps ask this per screen density, where `SMALLEST_PX` is one number for all.
    pub fn small_words(below: u32) -> Vec<(u32, String)> {
        sizes().lock().map_or_else(|_| Vec::new(), |v| {
            v.iter().filter(|(px, t)| *px < below && t.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !t.starts_with("‹")).cloned().collect()
        })
    }

    /// A line of the big game name (`title_block`) painted at `px`, its baseline at `y`, for tests/long_titles.rs:
    /// `POCKETUI_TITLE_BLOCKS` names the file the lines of the picture go to (size, main or sub, baseline, text).
    pub fn note_title(px: u32, sub: bool, y: i32, text: &str) {
        if std::env::var_os("POCKETUI_TITLE_BLOCKS").is_none() {
            return;
        }
        if let Ok(mut v) = titles().lock() {
            v.push(format!("{px}\t{}\t{y}\t{text}", if sub { "sub" } else { "main" }));
        }
    }

    /// The meta line under a game's name in the Shelf and Cabinet looks, for tests/meta_line.rs: `POCKETUI_META_LINES` names
    /// the file it goes to (the whole line in the interface's language, then the lines painted, tab apart; none painted when
    /// the room had none for it).
    pub fn note_meta(whole: &str, lines: &[String]) {
        if std::env::var_os("POCKETUI_META_LINES").is_none() {
            return;
        }
        if let Ok(mut v) = metas().lock() {
            v.push(std::iter::once(whole).chain(lines.iter().map(String::as_str)).collect::<Vec<_>>().join("\t"));
        }
    }

    fn metas() -> &'static Mutex<Vec<String>> {
        static METAS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        METAS.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn titles() -> &'static Mutex<Vec<String>> {
        static TITLES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
        TITLES.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn sizes() -> &'static Mutex<Vec<(u32, String)>> {
        static SIZES: OnceLock<Mutex<Vec<(u32, String)>>> = OnceLock::new();
        SIZES.get_or_init(|| Mutex::new(Vec::new()))
    }

    /// Strings whose ink a canvas's top or bottom edge cuts (more than 2 px): the canvas's first pixel, its width and
    /// height, the string. Only one painted straight into the whole picture is a fault (`V` in `finish`): a list's
    /// band cuts its rows at its edges on purpose.
    fn v_cuts() -> &'static Mutex<Vec<(usize, i32, i32, String)>> {
        static V: OnceLock<Mutex<Vec<(usize, i32, i32, String)>>> = OnceLock::new();
        V.get_or_init(|| Mutex::new(Vec::new()))
    }

    /// Ink from `y0` to `y1` in a canvas `h` high: the top or bottom edge cuts it by more than 2 px.
    pub(super) fn cut_vertically(y0: i32, y1: i32, h: i32) -> bool {
        y0 < -2 || y1 > h + 2
    }

    /// Of the strings cut at a canvas's top or bottom, those painted into the picture itself (first pixel `start`,
    /// `w` × `h`): a list's band or a layer cuts its own rows on purpose, the picture's edge cutting a heading is a fault.
    pub(super) fn whole_picture_cuts(v: &[(usize, i32, i32, String)], start: usize, w: i32, h: i32) -> Vec<&str> {
        v.iter().filter(|(at, cw, ch, s)| *at == start && *cw == w && *ch == h && !s.starts_with("‹hints"))
            .map(|(_, _, _, s)| s.as_str()).collect()
    }

    /// A new picture is painted: what was recorded before is not in it.
    pub fn reset() {
        if let Ok(mut v) = v_cuts().lock() {
            v.clear();
        }
        if let Ok(mut v) = sizes().lock() {
            v.clear();
        }
        if let Ok(mut v) = titles().lock() {
            v.clear();
        }
        if let Ok(mut v) = metas().lock() {
            v.clear();
        }
        if let Some(Ok(mut rec)) = record().map(|r| r.lock()) {
            rec.clear();
        }
        if let (Some(_), Ok(mut b)) = (record(), broken().lock()) {
            b.clear();
        }
    }

    /// Words up to this long are never broken in the middle: a column too narrow for them is the fault, not the word
    /// (a longer one may be a folder or a file name with no break mark).
    pub const SHORT_WORD: usize = 16;

    /// The short words torn across lines while measuring, with their pieces.
    type Torn = (String, Vec<String>);

    fn broken() -> &'static Mutex<Vec<Torn>> {
        static B: OnceLock<Mutex<Vec<Torn>>> = OnceLock::new();
        B.get_or_init(|| Mutex::new(Vec::new()))
    }

    /// A line of explanation rather than a name: three or more words, ending in a full stop (a name like "WarioWare: Mega Microgame$!" is none).
    pub fn is_sentence(s: &str) -> bool {
        let t = s.trim_end();
        t.split_whitespace().count() >= 3 && t.ends_with('.')
    }

    /// `word`, short as it is, was torn across lines because its column was too narrow: the picture's record says so
    /// (`W` and the word), which the size sweep treats like text running into other text (a Game Boy Advance
    /// page, 2026-11-03: "US$99.99" one character a line down a strip beside the prices).
    pub fn broken_word(word: &str, pieces: &[String]) {
        if record().is_none() {
            return;
        }
        if let Ok(mut b) = broken().lock() {
            if b.len() < 256 && !b.iter().any(|(w, _)| w == word) {
                b.push((word.to_string(), pieces.to_vec()));
            }
        }
    }

    /// The picture `buf` (`w` × `h`) is done: writes to the file of `POCKETUI_TEXT_BOXES`, one line each, `O` and
    /// the two strings for text whose ink runs into another string's by more than 2 px each way, `W` and the word for a short
/// word torn across lines by a column too narrow for it, `T` and the two for
    /// strings on one line closer than 3 px (they read as one), `E` and the string
    /// for text cut by the left or right edge of what it was painted into, `V` and the string for text the picture's own
    /// top or bottom edge cuts. Strings painted into another buffer (a layer
    /// mixed in later) are left out.
    pub fn finish(buf: &[u32], w: i32, h: i32) {
        finish_at(buf.as_ptr() as usize, buf.len(), w, h);
    }

    /// `finish` for the canvas the frame was painted into (`Canvas::id`; painted natively, its buffer is the screen's,
    /// a quarter of the design pixels the record is in).
    pub fn finish_canvas(c: &Canvas) {
        finish_at(c.id(), (c.w.max(0) as usize) * (c.h.max(0) as usize), c.w, c.h);
    }

    fn finish_at(start: usize, len: usize, w: i32, h: i32) {
        let Some(rec) = record() else { return };
        let Ok(rec) = rec.lock() else { return };
        let end = start + len * 4;
        let mut placed: Vec<(Rect, bool, &str)> = Vec::new();
        for (at, cw, (x0, y0, x1, y1), cut, s) in rec.iter() {
            if *cw != w || *at < start || *at >= end {
                continue;
            }
            let dy = ((at - start) / 4) as i32 / w;
            let r = (*x0, y0 + dy, *x1, y1 + dy);
            // Painted twice in the same place (a name under the moving highlight): one string.
            if !placed.iter().any(|(p, _, t)| *p == r && t == s) {
                placed.push((r, *cut, s));
            }
        }
        // Where each record goes: a batch job's own paths, else the variables'.
        let batch_outputs = BATCH_OUTPUTS.with(|cell| cell.borrow().clone());
        let record_path = |of: fn(&BatchOutputs) -> &Option<std::path::PathBuf>, var: &str| match &batch_outputs {
            Some(outputs) => of(outputs).clone(),
            None => std::env::var_os(var).map(std::path::PathBuf::from),
        };
        // The navigation explorer's record (`nav_probe`): every string and mark with its place, then left out of what follows,
        // which is about text.
        if let Some(path) = record_path(|o| &o.probe, crate::nav_probe::ENV) {
            crate::nav_probe::write(&path, &placed);
        }
        placed.retain(|(_, _, s)| !crate::nav_probe::is_mark(s));
        // A transcript of strings actually painted into this frame, after clipping and covered-dialog resets.
        // Unlike translation diagnostics it excludes width measurements and off-screen text.
        if let Some(path) = record_path(|o| &o.visible, "POCKETUI_VISIBLE_TEXT") {
            let text = placed.iter().filter(|(_, _, s)| !s.starts_with("‹hints") && !s.starts_with("‹row") && *s != "‹frame›")
                .map(|(_, _, s)| *s).collect::<Vec<_>>().join("\n");
            let _ = std::fs::write(path, text);
        }
        if let (Some(path), Ok(v)) = (record_path(|o| &o.titles, "POCKETUI_TITLE_BLOCKS"), titles().lock()) {
            let _ = std::fs::write(path, v.join("\n"));
        }
        if let (Some(path), Ok(v)) = (record_path(|o| &o.metas, "POCKETUI_META_LINES"), metas().lock()) {
            let _ = std::fs::write(path, v.join("\n"));
        }
        if let Some(path) = std::env::var_os("POCKETUI_LAYOUT_AUDIT") {
            let _ = std::fs::write(path, layout_audit(&placed));
        }
        let Some(path) = record_path(|o| &o.boxes, "POCKETUI_TEXT_BOXES") else { return };
        let mut out = String::new();
        // Only a word whose pieces were really painted: a layout that tried a narrower room and took another is no fault.
        if let Ok(b) = broken().lock() {
            for (word, pieces) in b.iter() {
                if pieces.iter().all(|p| placed.iter().any(|(_, _, s)| *s == p.as_str())) {
                    out += &format!("{}\t{word}\n", 'W');
                }
            }
        }
        for (i, (a, cut, sa)) in placed.iter().enumerate() {
            if *cut {
                out += &format!("{}\t{sa}\n", 'E');
            }
            for (b, _, sb) in &placed[i + 1..] {
                // The hint bar and its own keys and labels, which lie inside it.
                let inside = |r: &Rect, o: &Rect| r.0 >= o.0 && r.1 >= o.1 && r.2 <= o.2 && r.3 <= o.3;
                if (sa.starts_with("‹hints") && inside(b, a)) || (sb.starts_with("‹hints") && inside(a, b)) {
                    continue;
                }
                // A row's band (`area` "‹row›") holds its own text and its neighbours stand close: only a hint bar over it is a fault.
                if (sa.starts_with("‹row") && !sb.starts_with("‹hints")) || (sb.starts_with("‹row") && !sa.starts_with("‹hints")) {
                    continue;
                }
                let (ox, oy) = (a.2.min(b.2) - a.0.max(b.0), a.3.min(b.3) - a.1.max(b.1));
                let (first, second) = if sa <= sb { (sa, sb) } else { (sb, sa) };
                if ox > 2 && oy > 2 {
                    out += &format!("{}\t{first}\t{second}\n", 'O');
                } else if ox > -3 && oy * 2 > (a.3 - a.1).min(b.3 - b.1) && !punctuation(sa) && !punctuation(sb) {
                    // Side by side on one line with less than a space between them: they read as one word.
                    out += &format!("{}\t{first}\t{second}\n", 'T');
                }
            }
        }
        // Cut by the picture's own top or bottom edge, a heading half off the screen: nothing overlaps there either.
        if let Ok(v) = v_cuts().lock() {
            for s in whole_picture_cuts(&v, start, w, h) {
                out += &format!("{}\t{s}\n", 'V');
            }
        }
        let _ = std::fs::write(path, out);
        // A full stop or comma painted on its own after a bold word or a link (the manual's "Manual."): it belongs to the
        // word before it, close by design (alternative letters can stand closer to it than Barlow's).
        fn punctuation(s: &str) -> bool {
            let t = s.trim();
            !t.is_empty() && t.chars().all(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '…'))
        }
    }

    /// Text painted smaller than this (pixels, after the type scale) is reported as `S`.
    const SMALLEST_PX: u32 = 14;

    /// `POCKETUI_LAYOUT_AUDIT=<file>` (scripts/size-sweep.sh): what the O/T/E record cannot see because nothing overlaps.
    /// `N` and the strings: three or more strings stacked in one column that are each one or two characters (a value
    /// wrapped letter by letter, "US$99.99" as `U`/`S`/`$`...); `S`: a string of three or more letters painted
    /// smaller than `SMALLEST_PX` (a list row cut by its band has little ink left, so the ink's height says nothing).
    /// A word broken inside is the i18n record's `W`; text cut at a side edge, `E`.
    fn layout_audit(placed: &[(Rect, bool, &str)]) -> String {
        let mut out = String::new();
        let word = |s: &str| s.trim().chars().filter(|c| c.is_alphanumeric() || *c == '$').count();
        let below = |a: &Rect, b: &Rect| (b.0 - a.0).abs() <= 2 && b.1 >= a.1 && b.1 - a.1 <= (a.3 - a.1) * 2 + 4 && b.1 > a.1;
        for (a, _, sa) in placed.iter() {
            let n = sa.trim().chars().count();
            if sa.starts_with("‹hints") || sa.starts_with("‹row") {
                continue;
            }
            if (1..=2).contains(&n) && word(sa) > 0 {
                // The head of a column: nothing one or two characters wide right above it in the same column.
                let up = placed.iter().any(|(b, _, sb)| below(b, a) && (1..=2).contains(&sb.trim().chars().count()) && word(sb) > 0);
                let mut run = vec![*sa];
                let mut last = *a;
                if !up {
                    while let Some((b, _, sb)) = placed.iter().find(|(b, _, sb)| below(&last, b) && (1..=2).contains(&sb.trim().chars().count()) && word(sb) > 0) {
                        run.push(sb);
                        last = *b;
                    }
                    if run.len() >= 3 {
                        out += &format!("N\t{}\n", run.join(""));
                    }
                }
            }
        }
        if let Ok(v) = sizes().lock() {
            for (px, t) in v.iter().filter(|(px, t)| *px < SMALLEST_PX && t.chars().filter(|c| c.is_alphabetic()).count() >= 3 && !t.starts_with("‹hints")) {
                out += &format!("{}\t{px}\t{t}\n", 'S');
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A word torn into pieces (no room for it whole) never leaves a name's mark (`i18n::keep_name`) at a piece's end:
    /// the "Pocket" after it would lose it and say "Brick" on the Brick.
    #[test]
    fn a_torn_word_keeps_a_names_mark_with_its_pocket() {
        let mut text = Text::builtin();
        let word = format!("WWWWWWWW{}", crate::i18n::keep_name("Pocket!"));
        let max = text.width_raw(Face::Body, 28, "WWWWWWWW");
        let pieces = text.pieces(Face::Body, 28, &word, max);
        assert!(pieces.len() > 1, "{pieces:?}");
        assert!(pieces.iter().all(|p| !p.ends_with(crate::i18n::NAME_MARK)), "{pieces:?}");
        assert!(pieces.iter().any(|p| p.starts_with(&format!("{}P", crate::i18n::NAME_MARK))), "{pieces:?}");
    }

    /// Hangul reaches above a Latin capital (22.11.2026: the pause menu's Korean save notice ran into the game's name);
    /// Latin text, accents included, has no rise, so the pages of the other languages keep every pixel.
    #[test]
    fn korean_letters_rise_above_latin_ones_and_latin_text_has_no_rise() {
        let mut text = Text::builtin();
        for px in [24, 32, 40] {
            assert!(text.cjk_rise(Face::Body, px, "SD 카드 저장 실패") > 0, "{px}");
            assert_eq!(text.cjk_rise(Face::Body, px, "Couldn't save to the SD card. Écran, Ñ"), 0, "{px}");
            assert!(text.cjk_rise(Face::Title, 44 + px, "Tắt") > 0, "{px}: Vietnamese stacked marks");
        }
    }

    #[test]
    fn a_heading_half_off_the_top_of_the_picture_is_found_a_bands_cut_row_is_not() {
        // "Quick settings" painted with its baseline 30 px down in a 50 px face: ink from -18 to 36 (2026-11-03 report).
        assert!(boxes::cut_vertically(-18, 36, 480));
        assert!(!boxes::cut_vertically(10, 58, 480), "ink inside the canvas");
        assert!(!boxes::cut_vertically(-2, 40, 480), "up to 2 px is the glyphs' soft edge");
        assert!(boxes::cut_vertically(450, 500, 480), "the bottom edge too");
        let v = vec![(100, 640, 480, "Quick settings".to_string()), (900, 640, 120, "Row".to_string()), (100, 640, 480, "‹hints".to_string())];
        assert_eq!(boxes::whole_picture_cuts(&v, 100, 640, 480), vec!["Quick settings"], "only the picture's own, no hint bar");
    }

    #[test]
    fn a_long_path_keeps_its_end_and_a_long_title_takes_two_lines() {
        let mut t = Text::builtin();
        let path = "/storage/newuser-test/roms/gba";
        let room = t.width(Face::Body, 21, "…/roms/gba") + 4;
        assert!(t.width(Face::Body, 21, path) > room);
        assert_eq!(t.fit_path(Face::Body, 21, path, room), "…/roms/gba");
        let tight = t.width(Face::Body, 21, "…/gba") + 4;
        assert_eq!(t.fit_path(Face::Body, 21, path, tight), "…/gba");
        assert_eq!(t.fit_path(Face::Body, 21, path, 4000), path, "whole when it fits");
        assert!(t.fit_path(Face::Body, 21, "/storage/roms/a-very-long-folder-name", 60).ends_with('…'), "a last part wider than the room is cut");
        let room = t.width(Face::Title, 37, "Game Boy Adv") + 4;
        assert_eq!(t.title_lines(Face::Title, 37, "Game Boy Advance", room), ["Game Boy", "Advance"]);
        assert_eq!(t.title_lines(Face::Title, 37, "Game Boy", 4000), ["Game Boy"]);
    }

    #[test]
    fn a_wrapped_paragraph_does_not_end_on_one_word() {
        let mut t = Text::builtin();
        t.set_translate(false);
        let s = "Entfällt, solange die Farbkorrektur des Emulators an ist.";
        // The room that holds everything up to "an": the old wrap put "ist." alone on the second line.
        let room = t.width(Face::Body, 30, "Entfällt, solange die Farbkorrektur des Emulators an") + 2;
        assert_eq!(t.wrap_prose(Face::Body, 30, s, room), ["Entfällt, solange die Farbkorrektur des Emulators", "an ist."]);
        // A single word, or two words that fit on a line, is left alone.
        assert_eq!(t.wrap_prose(Face::Body, 30, "Zurück", 4000), ["Zurück"]);
        assert_eq!(t.wrap_prose(Face::Body, 30, s, 4000), [s]);
        assert_eq!(t.wrap(Face::Body, 30, s, room), ["Entfällt, solange die Farbkorrektur des Emulators an", "ist."], "plain wrap is as it was");
    }

    /// `draw` as it was before the inside-the-picture path: one `blend` (with its bounds test) per pixel.
    #[allow(clippy::too_many_arguments)]
    fn draw_by_blend(t: &mut Text, c: &mut Canvas, face: Face, px: u32, x: i32, baseline: i32, color: u32, s: &str) {
        let mut pen = x as f32;
        for ch in s.chars() {
            let (m, bitmap) = t.glyph(face, px, ch).clone();
            let (gx, gy) = (pen.round() as i32 + m.xmin, baseline - m.height as i32 - m.ymin);
            for row in 0..m.height {
                for col in 0..m.width {
                    let a = bitmap[row * m.width + col];
                    if a > 0 {
                        c.blend(gx + col as i32, gy + row as i32, color, a);
                    }
                }
            }
            pen += m.advance_width;
        }
    }

    /// A one-time download code on the screen: painted pixel for pixel as plain text, recorded only masked, so the
    /// visible-text file (and every other record of what was painted) never holds it.
    #[test]
    fn a_private_string_paints_the_same_pixels_but_is_recorded_only_masked() {
        let mut t = Text::builtin();
        t.set_translate(false);
        let (shown, logged) = ("203.0.113.9:41234/k7m2qx9pa4hdw6", "203.0.113.9:41234/••••••••••••••");
        let (mut a, mut b) = (vec![0u32; 400 * 60], vec![0u32; 400 * 60]);
        let (_, plain) = boxes::capture_drawn(|| t.draw(&mut Canvas::new(&mut a, 400, 60), Face::Body, 24, 4, 40, 0xffffff, shown));
        let (_, private) = boxes::capture_drawn(|| t.draw_private(&mut Canvas::new(&mut b, 400, 60), Face::Body, 24, 4, 40, 0xffffff, shown, logged));
        assert!(a == b, "the same pixels on the screen");
        assert_eq!(plain.iter().map(|p| p.2.as_str()).collect::<Vec<_>>(), [shown]);
        assert_eq!(private.iter().map(|p| p.2.as_str()).collect::<Vec<_>>(), [logged], "only the masked form is recorded");
        assert_eq!(private[0].0, plain[0].0, "in the same place");
        // Strings after it are recorded as themselves again.
        let (_, after) = boxes::capture_drawn(|| t.draw(&mut Canvas::new(&mut a, 400, 60), Face::Body, 24, 4, 40, 0xffffff, "after"));
        assert_eq!(after[0].2, "after");
    }

    #[test]
    fn text_inside_and_at_the_edges_of_the_picture_comes_out_pixel_for_pixel_as_blending_each_pixel() {
        let mut t = Text::builtin();
        // Colours with the top byte set too: the picture is 0RGB, what is painted keeps its three channels.
        for (face, px, color, bg) in [(Face::Body, 30, 0xece9e1u32, 0x12161bu32), (Face::Body, 36, 0x12161b, 0xf3efe7), (Face::Title, 50, 0xffffff, 0x000000)] {
            // Fully inside, and partly out on every side.
            for (x, base) in [(40, 60), (-12, 60), (200, 60), (40, 8), (40, 78), (150, 40)] {
                let (mut a, mut b) = (vec![bg; 220 * 80], vec![bg; 220 * 80]);
                t.draw(&mut Canvas::new(&mut a, 220, 80), face, px, x, base, color, "Wi-Fi 12:34 ÄÖ");
                draw_by_blend(&mut t, &mut Canvas::new(&mut b, 220, 80), face, px, x, base, color, "Wi-Fi 12:34 ÄÖ");
                assert!(a == b, "{} {px} at {x},{base}", if face == Face::Title { "title" } else { "body" });
            }
        }
    }

    /// First-run test 2026-10-24, finding #9: "Ünïcödé ✓ Spiel" showed an empty box for the tick. Since 2026-11-13 a letter
    /// no face has is no longer a question mark either (snapshot: "Also known as Nintendo GameCube, ????????????").
    #[test]
    fn a_character_the_font_lacks_is_left_out_or_written_in_latin_never_a_box_or_a_question_mark() {
        let mut t = Text::builtin().with_fallback(None).without_own_cjk();
        for face in [Face::Body, Face::Title] {
            assert!(!t.has_glyph(face, '✓') && !t.has_glyph(face, 'ド'), "the test needs characters Barlow lacks");
            assert_eq!(t.width(face, 30, "A✓B\u{200b}"), t.width(face, 30, "AB"), "a mark: nothing, no box");
            // A kana is read as Latin letters, a kanji or a Thai letter between two letters is not there at all.
            assert_eq!(t.width(face, 30, "ドラ"), t.width(face, 30, "Dora"));
            assert_eq!(t.width(face, 30, "A国B"), t.width(face, 30, "AB"));
            // Even a string that skips the translation step (`width_plain`, a word measured by itself) has no "?" in it.
            assert_eq!(t.width_plain(face, 30, "国"), 0);
            assert_eq!(t.width_plain(face, 30, "ドラ"), 0);
            let (mut a, mut b) = (vec![0u32; 300 * 60], vec![0u32; 300 * 60]);
            t.draw(&mut Canvas::new(&mut a, 300, 60), face, 30, 10, 40, 0xffffff, "Spiel ✓ ド");
            t.draw(&mut Canvas::new(&mut b, 300, 60), face, 30, 10, 40, 0xffffff, "Spiel  Do");
            assert!(a == b);
        }
    }

    /// The system's Noto Sans CJK for the tests: `POCKETUI_TEST_CJK_FONT`, else the one of an unpacked ROCKNIX image on
    /// the development computer. Without it the tests that need it say so and pass.
    pub(crate) fn test_cjk_font() -> Option<PathBuf> {
        let path = std::env::var_os("POCKETUI_TEST_CJK_FONT")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/tmp/rocknix-root-20261001").join(crate::text_fallback::SYSTEM_CJK.trim_start_matches('/')));
        if path.is_file() {
            Some(path)
        } else {
            eprintln!("SKIPPED: no Noto Sans CJK at {} (set POCKETUI_TEST_CJK_FONT to ROCKNIX's NotoSansCJKsc-Regular.otf)", path.display());
            None
        }
    }

    /// Where `s` puts ink, painted at `px` from x 10 on baseline 100: (x0, y0, x1, y1).
    fn ink(t: &mut Text, face: Face, px: u32, s: &str) -> (i32, i32, i32, i32) {
        let (w, h) = (1400, 200);
        let mut buf = vec![0u32; (w * h) as usize];
        t.draw(&mut Canvas::new(&mut buf, w as u32, h as u32), face, px, 10, 100, 0xffffff, s);
        let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
        for (i, &p) in buf.iter().enumerate() {
            if p & 0xff > 96 {
                let (x, y) = (i as i32 % w, i as i32 / w);
                (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
            }
        }
        (x0, y0, x1, y1)
    }

    #[test]
    fn a_japanese_letter_comes_from_the_fallback_font_and_latin_ones_stay_barlow() {
        let Some(font) = test_cjk_font() else { return };
        let mut plain = Text::builtin();
        let mut t = Text::builtin().with_fallback(Some(font));
        for face in [Face::Body, Face::Title] {
            // Latin letters and "?" itself, pixel for pixel as without the fallback.
            for s in ["Super Mario World", "Wi-Fi 12:34 ÄÖ ?"] {
                let (mut a, mut b) = (vec![0u32; 600 * 60], vec![0u32; 600 * 60]);
                t.draw(&mut Canvas::new(&mut a, 600, 60), face, 30, 10, 40, 0xffffff, s);
                plain.draw(&mut Canvas::new(&mut b, 600, 60), face, 30, 10, 40, 0xffffff, s);
                assert!(a == b, "{s}");
            }
            // Kana and kanji: each a glyph of its own with ink, no "?" any more.
            assert_ne!(t.width(face, 30, "ドラ"), t.width(face, 30, "??"));
            for ch in "ファイナルファンタジー国".chars() {
                let (x0, _, x1, _) = ink(&mut t, face, 37, &ch.to_string());
                assert!(x1 > x0, "{ch} has ink");
            }
            // Neither font has it (a game controller emoji): left out as before.
            assert_eq!(t.width(face, 30, "A🎮B"), t.width(face, 30, "AB"));
            assert_eq!(t.width(face, 30, "A\u{200b}B"), t.width(face, 30, "AB"), "a zero-width mark stays zero-width");
        }
        assert!(t.fallback_cache().1 > 20, "kept apart from Barlow's glyphs: {:?}", t.fallback_cache());
        assert_eq!(plain.fallback_cache(), (0, 0));
    }

    #[test]
    fn japanese_letters_stand_on_the_baseline_as_high_as_the_capitals_and_a_little_more() {
        let Some(font) = test_cjk_font() else { return };
        let mut t = Text::builtin().with_fallback(Some(font));
        for (face, px) in [(Face::Title, 37), (Face::Title, 67), (Face::Body, 28), (Face::Body, 36)] {
            let cap = ink(&mut t, face, px, "H");
            let kanji = ink(&mut t, face, px, "国");
            let (ch, kh) = (cap.3 - cap.1, kanji.3 - kanji.1);
            assert!(kh * 6 >= ch * 6 + ch / 2 && kh * 6 <= ch * 8, "{px}: 国 {kh} px high next to H {ch} px");
            let (cm, km) = (cap.1 + cap.3, kanji.1 + kanji.3);
            assert!((cm - km).abs() <= 2, "{px}: centred on the capitals: {cap:?} {kanji:?}");
            // A kana run and a Latin one on one line: no letter far above or below the other.
            let mixed = ink(&mut t, face, px, "ファイナルファンタジーVI");
            assert!(mixed.1 >= cap.1 - ch / 4 && mixed.3 <= cap.3 + ch / 4, "{px}: {mixed:?} next to H {cap:?}");
        }
        // The title face is the bolder one: its glyph has more ink at the same size.
        let ink_sum = |t: &mut Text, face: Face| {
            let mut buf = vec![0u32; 120 * 120];
            t.draw(&mut Canvas::new(&mut buf, 120, 120), face, 60, 10, 90, 0xffffff, "国");
            buf.iter().map(|p| p & 0xff).sum::<u32>()
        };
        assert!(ink_sum(&mut t, Face::Title) > ink_sum(&mut t, Face::Body));
    }

    /// The pixels of `s` painted by `t`.
    fn pixels(t: &mut Text, face: Face, px: u32, s: &str) -> Vec<u32> {
        let mut buf = vec![0u32; 1400 * 120];
        t.draw(&mut Canvas::new(&mut buf, 1400, 120), face, px, 10, 80, 0xffffff, s);
        buf
    }

    /// A card without the Chinese font files and without a system CJK font (pocket-ui's own fonts are files since
    /// Chinese, 24.11.2026; the Brick had neither before).
    #[test]
    fn without_any_cjk_font_a_japanese_name_is_written_in_latin_letters_never_as_question_marks() {
        for path in [Some(PathBuf::from("/nonexistent/NotoSansCJKsc-Regular.otf")), None] {
            let mut t = Text::builtin().with_fallback(path.clone()).without_own_cjk();
            for face in [Face::Body, Face::Title] {
                // Kana and hangul as Latin letters: the same pixels as the Latin text itself, and not "?" for each.
                for (name, latin) in [
                    ("ニンテンドーゲームキューブ", "Nintendoogeemukyuubu"),
                    ("ファイナルファンタジーVI ✓", "FainarufantajiiVI ✓"),
                    ("ＦＩＮＡＬ　ＦＡＮＴＡＳＹ", "FINAL FANTASY"),
                ] {
                    assert!(pixels(&mut t, face, 30, name) == pixels(&mut t, face, 30, latin), "{path:?}: {name}");
                    assert_eq!(t.width(face, 30, name), t.width(face, 30, latin), "{name}");
                    let marks = "?".repeat(name.chars().count());
                    assert!(pixels(&mut t, face, 30, name) != pixels(&mut t, face, 30, &marks), "{name} is not painted as {marks}");
                }
                // Kanji are left out; a name of nothing else is painted as "…", never as a gap or as "?".
                assert_eq!(t.width(face, 30, "聖剣伝説2"), t.width(face, 30, "2"));
                assert!(pixels(&mut t, face, 30, "任天堂") == pixels(&mut t, face, 30, "…"));
                assert!(pixels(&mut t, face, 30, "任天堂") != vec![0u32; 1400 * 120]);
                // Names, wrapped and cut: the lines are what is painted.
                assert_eq!(t.fit_name(face, 30, "ファイナルファンタジーVI", 5000), "FainarufantajiiVI");
                // Hangul is not: pocket-ui has a Korean font of its own (`text_fallback::korean`), the name stays Korean.
                assert_eq!(t.fit_name(face, 30, "마리오 카트", 5000), "마리오 카트");
                assert!(pixels(&mut t, face, 30, "마리오 카트") != pixels(&mut t, face, 30, "Mario Kateu"));
            }
            // Kana only: nothing to draw ahead without the system's font (the Korean lines above did use the cache).
            let mut t = Text::builtin().with_fallback(path.clone()).without_own_cjk();
            t.prewarm_names(["スーパーマリオワールド"]);
            t.finish_prewarm();
            assert_eq!(t.fallback_cache(), (0, 0), "nothing drawn ahead either");
        }
    }

    #[test]
    fn a_string_every_face_can_draw_is_painted_as_it_is_with_no_copy() {
        let mut t = Text::builtin().with_fallback(None).without_own_cjk();
        for s in ["Super Mario World", "Pokémon Rubis ñandú ÄÖÜ", "1–4 players · ‹ Original ›"] {
            assert!(matches!(t.translated(s), crate::i18n::Tr::Same(_)), "{s}");
        }
        assert!(matches!(t.translated("ゲーム"), crate::i18n::Tr::Shared(_)));
        // Asked again, the same shared string: nothing is made per frame.
        let (a, b) = (t.translated("ゲーム"), t.translated("ゲーム"));
        match (a, b) {
            (crate::i18n::Tr::Shared(a), crate::i18n::Tr::Shared(b)) => assert!(Arc::ptr_eq(&a, &b)),
            _ => panic!("shared"),
        }
    }

    #[test]
    fn the_fallback_glyphs_never_take_more_than_their_share_of_memory() {
        let Some(font) = test_cjk_font() else { return };
        let mut t = Text::builtin().with_fallback(Some(font));
        // Big kanji (the search's letter flash is 200 px): a few hundred pass the limit.
        let many: String = ('一'..='\u{4fff}').step_by(3).take(600).collect();
        let mut most = 0;
        for ch in many.chars() {
            t.width(Face::Title, 200, &ch.to_string());
            most = most.max(t.fallback_cache().0);
        }
        assert!(most <= FALLBACK_BYTES + 64 * 1024, "at most one glyph past the limit: {most}");
        assert!(t.fallback_cache().1 < 600, "emptied on the way: {:?}", t.fallback_cache());
        // Drawn again as they are needed, the same as the first time.
        let mut fresh = Text::builtin().with_fallback(test_cjk_font());
        assert_eq!(ink(&mut t, Face::Title, 50, "一丁"), ink(&mut fresh, Face::Title, 50, "一丁"));
    }

    /// Names drawn ahead in Japan's letter forms are of no use once the page is Chinese: they wait finished in
    /// `warm_names` while the language changes, and must not be taken in afterwards. Here and in a `helper` made then.
    #[test]
    fn letters_drawn_ahead_for_japanese_never_reach_a_chinese_page() {
        use crate::i18n::Lang;
        let _lang = crate::i18n::for_this_thread(Lang::Ja);
        let fresh = |name: &str| pixels(&mut Text::builtin().with_fallback(None), Face::Title, 37, name);
        let ja = fresh("骨");
        let zh = {
            let _lang = crate::i18n::for_this_thread(Lang::Zh);
            fresh("骨")
        };
        assert!(ja != zh, "the two forms look the same: this test proves nothing");
        let held = || {
            let mut t = Text::builtin().with_fallback(None);
            t.prewarm_names(["骨"]);
            let glyphs = t.warm_names.take().expect("a thread draws the name ahead").recv().expect("its glyphs");
            assert!(!glyphs.is_empty());
            let (tx, rx) = mpsc::channel();
            tx.send(glyphs).unwrap();
            t.warm_names = Some(rx);
            t
        };
        let mut stays = held();
        let drawn = stays.drawn_on_the_spot();
        assert!(pixels(&mut stays, Face::Title, 37, "骨") == ja);
        assert_eq!(stays.drawn_on_the_spot(), drawn, "on a Japanese page they are taken in");
        for helper in [false, true] {
            let mut t = held();
            let _lang = crate::i18n::for_this_thread(Lang::Zh);
            let got = if helper { pixels(&mut t.helper(), Face::Title, 37, "骨") } else { pixels(&mut t, Face::Title, 37, "骨") };
            assert!(got == zh, "Japan's form on a Chinese page (helper: {helper})");
        }
    }

    /// A `helper`'s glyphs stay within its own, smaller share, and it draws what its owner draws.
    #[test]
    fn a_helper_keeps_fewer_fallback_glyphs() {
        let _lang = crate::i18n::for_this_thread(crate::i18n::Lang::Zh);
        let mut own = Text::builtin().with_fallback(None);
        let mut helper = own.helper();
        let mut most = 0;
        let mut asked = 0;
        for ch in ('一'..='\u{4fff}').step_by(3).take(300) {
            helper.width(Face::Title, 120, &ch.to_string());
            let now = helper.fallback_cache().0;
            asked += if now > most { now - most } else { 0 };
            most = most.max(now);
        }
        assert!(asked > HELPER_FALLBACK_BYTES * 9 / 10, "too few letters to fill it: {asked}");
        assert!(most <= HELPER_FALLBACK_BYTES + 32 * 1024, "at most one glyph past its share: {most}");
        assert!(helper.fallback_cache().1 < 300, "emptied on the way: {:?}", helper.fallback_cache());
        assert_eq!(ink(&mut helper, Face::Title, 37, "一丁"), ink(&mut own, Face::Title, 37, "一丁"));
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_the_letters_of_japanese_names_are_drawn_ahead_and_a_plain_library_starts_no_thread() {
        let mut t = Text::builtin().with_fallback(Some(PathBuf::from("/nonexistent/NotoSansCJKsc-Regular.otf")));
        t.prewarm_names(["Super Mario World", "Tetris", "Mega Man X"]);
        assert!(t.warm_names.is_none(), "only plain ASCII names: no thread");
        // Accents Barlow has: looked at on the thread, nothing kept, the font never needed.
        t.prewarm_names(["Pokémon Gold", "Ōkami"]);
        t.finish_prewarm();
        assert_eq!(t.fallback_cache(), (0, 0));
        let Some(font) = test_cjk_font() else { return };
        let names = ["ファイナルファンタジーVI", "スーパーマリオワールド", "ゼルダの伝説 神々のトライフォース", "Tetris"];
        let mut ahead = Text::builtin().with_fallback(Some(font.clone()));
        let t0 = std::time::Instant::now();
        ahead.prewarm_names(names);
        assert!(t0.elapsed() < crate::testutil::timeout(std::time::Duration::from_millis(20)), "the caller only starts a thread: {:?}", t0.elapsed());
        ahead.finish_prewarm();
        let before = ahead.drawn_on_the_spot();
        let mut plain = Text::builtin().with_fallback(Some(font));
        for name in names {
            assert_eq!(ink(&mut ahead, Face::Title, 37, name), ink(&mut plain, Face::Title, 37, name), "{name}");
        }
        let kana_drawn = ahead.drawn_on_the_spot() - before;
        assert!(plain.drawn_on_the_spot() > 25 + kana_drawn, "the CJK letters were there already ({kana_drawn} drawn, Barlow's own letters only)");
        let letters = letters_for_fallback(&ahead.title, &ahead.body, names.iter().copied(), 3);
        assert_eq!(letters.len(), 3);
        assert_eq!(letters[0], 'ー', "the most frequent first: {letters:?}");
    }

    /// Prints what the fallback font costs here (`cargo test --profile gate --lib fallback_cost -- --nocapture`).
    #[test]
    fn fallback_cost() {
        let Some(font) = test_cjk_font() else { return };
        let t0 = std::time::Instant::now();
        let f = crate::text_fallback::open(&font).expect("the font opens");
        let open = t0.elapsed();
        let fit = crate::text_fallback::Fit { scale: 0.9, rise: 0.0, bold: 0.028 };
        let letters: Vec<char> = "ファイナルファンタジースーパーマリオワールドゼルダの伝説神々のトライフォース".chars().collect();
        let t1 = std::time::Instant::now();
        for &ch in &letters {
            f.raster(ch, 37, fit);
        }
        let per37 = t1.elapsed() / letters.len() as u32;
        let t2 = std::time::Instant::now();
        for &ch in &letters {
            f.raster(ch, 67, fit);
        }
        let per67 = t2.elapsed() / letters.len() as u32;
        eprintln!("fallback cost: open {open:?} (first in this process: {}), a glyph at 37 px {per37:?}, at 67 px {per67:?}", open.as_micros() > 0);
    }

    #[test]
    fn glyphs_drawn_ahead_of_time_are_the_ones_a_frame_would_draw() {
        let mut ahead = Text::builtin();
        ahead.prewarm();
        let mut plain = Text::builtin();
        let (mut a, mut b) = (vec![0x12161bu32; 400 * 60], vec![0x12161bu32; 400 * 60]);
        // Wait for the thread (a glyph it has not drawn yet would be drawn on the spot, which proves nothing).
        ahead.finish_prewarm();
        ahead.draw(&mut Canvas::new(&mut a, 400, 60), Face::Body, 30, 10, 40, 0xece9e1, "Choose how the shelf looks, ‹ Dark ›");
        plain.draw(&mut Canvas::new(&mut b, 400, 60), Face::Body, 30, 10, 40, 0xece9e1, "Choose how the shelf looks, ‹ Dark ›");
        assert!(a == b);
        assert_eq!(ahead.drawn_on_the_spot(), 0, "every letter was there");
        assert!(plain.drawn_on_the_spot() > 10, "a Text without the thread draws each letter once");
    }

    #[test]
    fn a_word_wider_than_the_line_is_broken_after_a_slash_and_nothing_is_lost() {
        let mut t = Text::builtin();
        let path = "/storage/.config/pocket-ui.rescue-20261023-074130/and/a/very/long/folder/name";
        let lines = t.wrap(Face::Body, 28, &format!("Moved to {path}."), 400);
        assert!(lines.len() > 2, "{lines:?}");
        assert!(lines.iter().all(|l| t.width(Face::Body, 28, l) <= 400), "{lines:?}");
        assert_eq!(lines.concat().replace(' ', ""), format!("Movedto{path}."), "every letter is there, in order");
        assert!(lines[1..lines.len() - 1].iter().all(|l| l.ends_with(['/', '.', '-', '_'])), "broken after a mark: {lines:?}");
        assert_eq!(t.wrap(Face::Body, 28, "Short words only", 400), ["Short words only"], "as before when everything fits");
    }

    #[test]
    fn a_paragraph_given_fewer_lines_ends_its_last_one_with_an_ellipsis() {
        let mut t = Text::builtin();
        let s = "Nothing leaves the Pocket until you pair a device. BIOS stays home unless you share it.";
        let all = t.wrap(Face::Body, 28, s, 300);
        assert!(all.len() > 2);
        assert_eq!(t.wrap_at_most(Face::Body, 28, s, 300, 9), all, "room for all of them: as wrap");
        let two = t.wrap_at_most(Face::Body, 28, s, 300, 2);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0], all[0]);
        assert!(two[1].ends_with('…') && t.width(Face::Body, 28, &two[1]) <= 300, "{two:?}");
        assert!(t.wrap_at_most(Face::Body, 28, s, 300, 0).is_empty());
    }

    #[test]
    fn a_sentence_cut_by_fit_ends_at_a_whole_word_and_a_name_where_it_ends() {
        let mut t = Text::builtin();
        let s = "The web interface uses ROCKNIX's login (root). Turn Syncthing off and on again to secure it.";
        for width in (200..700).step_by(11) {
            let cut = t.fit(Face::Body, 24, s, width);
            let shown = cut.trim_end_matches('…');
            assert!(s.starts_with(shown), "{width}: {cut}");
            assert!(cut == s || s[shown.len()..].starts_with(' '), "cut inside a word at {width}: {cut}");
        }
        // A name is cut where the room ends.
        let name = "Castlevania - Symphony of the Night";
        assert!(t.fit(Face::Body, 24, name, 200).ends_with('…'));
    }

    /// Sync at 1280x720 in Large text showed "Saves changed on two devices. Choose whic…": the last line is cut at a
    /// word, never inside one.
    #[test]
    fn a_paragraph_cut_to_fewer_lines_ends_at_a_whole_word() {
        let mut t = Text::builtin();
        let s = "Save conflict between devices. Pick which to keep.";
        for width in (180..400).step_by(7) {
            let one = t.wrap_prose_at_most(Face::Body, 30, s, width, 1);
            let shown = one[0].trim_end_matches('…').trim_end();
            assert!(s.starts_with(shown), "{width}: {one:?}");
            let rest = &s[shown.len()..];
            assert!(rest.is_empty() || rest.starts_with(' '), "cut inside a word at {width}: {one:?}");
        }
    }

    /// How many pixels of `a` and `b` (painted at `px`) differ, with the pen on the same baseline, an ink pixel being
    /// one at half coverage or more; and the height of a capital in screen pixels.
    fn glyph_difference(t: &mut Text, face: Face, px: u32, a: char, b: char) -> (usize, usize) {
        let ((ma, ga), (mb, gb)) = (t.glyph(face, px, a).clone(), t.glyph(face, px, b).clone());
        let capital = t.glyph(face, px, 'H').0.height;
        // Ink at (x, y) from the pen on the baseline, y down, as `draw` places a glyph's rows.
        let at = |m: &Metrics, g: &[u8], x: i32, y: i32| {
            let (col, row) = (x - m.xmin, y + m.height as i32 + m.ymin);
            (0..m.width as i32).contains(&col) && (0..m.height as i32).contains(&row) && g[row as usize * m.width + col as usize] >= 128
        };
        let mut differ = 0;
        // Across both glyphs' ink wherever it starts: Departure Mono's letters stand a whole font pixel in (`xmin`).
        let (left, right) = (ma.xmin.min(mb.xmin) - 2, (ma.xmin + ma.width as i32).max(mb.xmin + mb.width as i32) + 2);
        for y in -(ma.height.max(mb.height) as i32) - 2..2 {
            for x in left..right {
                differ += usize::from(at(&ma, &ga, x, y) != at(&mb, &gb, x, y));
            }
        }
        (differ, capital)
    }

    /// Look-alike pairs and how many font pixels (n x n each) of ink they must differ by: the letters and digits of a
    /// pixel face that read as another (Retro clip, 06.11.2026; "Chrono Trigger" read "Ohrono", "description"
    /// "desoription", 07.11.2026). The small c is the o minus the three pixels of its right side, and the font's own
    /// outlines sit a few units off the pixel grid (a stroke of 102 units on a pixel of 92), so it gets two; the
    /// notch it had before was one.
    const LOOK_ALIKES: [(char, char, usize); 7] = [('8', 'S', 3), ('5', 'S', 3), ('0', 'O', 3), ('2', 'Z', 3), ('8', 'B', 3), ('C', 'O', 3), ('c', 'o', 2)];
    /// The sizes the pixel faces are painted at: the status corner, rows, headings, the titles on cards (50 and 67, a
    /// Large text and 1240x1080 grow them) and the biggest a title gets.
    const LOOK_ALIKE_SIZES: [u32; 15] = [21, 28, 30, 37, 44, 46, 50, 56, 67, 80, 96, 120, 150, 180, 240];

    /// Retro's letters as the Retro clip showed them (06.11.2026): Pixelify between whole pixels per font pixel came
    /// out with grey edges and strokes of two and three pixels, its "8" read as "S", "Z" as "2", "C" as "O". At every
    /// size, from the pause menu's notes to the biggest title, every pixel is ink or not, and the look-alikes differ by
    /// whole font pixels.
    /// Both of Retro's letters (`font_style::RetroLetters`, 0.3.2): Departure Mono, the default, and Pixelify Sans.
    #[test]
    fn retro_letters_are_crisp_and_digits_tell_apart_from_letters() {
        // Pixelify's capitals are seven font pixels high, Departure Mono's eight.
        for (letters, rows) in [(RetroLetters::Departure, 8), (RetroLetters::Pixelify, 7)] {
            font_style::set_retro_letters(letters);
            let mut t = Text::builtin().pinned_to(FontStyle::Retro);
            for face in [Face::Body, Face::Title] {
                for px in LOOK_ALIKE_SIZES {
                    for ch in "Slot 3 · heute 11:41 48% Zurück SELECT Chrono Trigger description ñ¿¡".chars() {
                        let (_, bitmap) = t.glyph(face, px, ch).clone();
                        assert!(bitmap.iter().all(|&v| v == 0 || v == 255), "{letters:?} {face:?} {px} px {ch:?}: grey edges");
                    }
                    for (a, b, pixels) in LOOK_ALIKES {
                        let (differ, capital) = glyph_difference(&mut t, face, px, a, b);
                        // Whole font pixels: a capital is `rows` of them high.
                        let n = (capital / rows).max(1);
                        assert!(differ >= pixels * n * n, "{letters:?} {face:?} {px} px: {a:?} and {b:?} differ by {differ} pixels only (font pixel {n})");
                    }
                }
            }
        }
        font_style::set_retro_letters(RetroLetters::Departure);
    }

    /// Retro's letters as painted (0.3.2): Departure Mono by default, every letter as far on as the next and every font
    /// pixel the same whole number of screen pixels; a Text in use follows a change to Pixelify by itself.
    #[test]
    fn retro_paints_departure_mono_on_its_grid_and_follows_a_change_to_pixelify() {
        font_style::set_retro_letters(RetroLetters::Departure);
        let mut t = Text::builtin().pinned_to(FontStyle::Retro);
        for face in [Face::Body, Face::Title] {
            for px in LOOK_ALIKE_SIZES {
                let (narrow, wide) = (t.width(face, px, "iiiiiiii"), t.width(face, px, "MMMMMMMM"));
                assert_eq!(narrow, wide, "{face:?} {px} px: Departure Mono's letters are all as wide");
                let (m, _) = t.glyph(face, px, 'H').clone();
                assert_eq!(m.height % 8, 0, "{face:?} {px} px: a capital of {} pixels is not 8 whole font pixels", m.height);
                assert_eq!(m.advance_width as usize % (m.height / 8), 0, "{face:?} {px} px: letters a whole number of font pixels apart");
            }
        }
        // A 640x480 screen shows the 1280x960 canvas at half (`scaled_layout::step`): every font pixel an even number of
        // canvas pixels, whole pixels of the screen, or the one half step between one and two (three canvas pixels,
        // `on_screen_grid`); the Text in use draws its glyphs anew.
        crate::scaled_layout::set_step((1280, 960), (640, 480));
        for face in [Face::Body, Face::Title] {
            for px in LOOK_ALIKE_SIZES {
                let (m, g) = t.glyph(face, px, 'H').clone();
                let n = m.height / 8;
                assert!(m.height % 8 == 0 && (n % 2 == 0 || n == 3), "{face:?} {px} px on 640x480: a font pixel of {n} canvas pixels");
                assert!(g.iter().all(|&v| v == 0 || v == 255), "{face:?} {px} px on 640x480: grey edges");
            }
        }
        // And where they land: drawn at an odd place, every font pixel of a whole step still fills a whole 2x2 block of
        // the canvas, one pixel of the screen (the 640x480 picture showed half-grey letters before).
        for (face, px) in [(Face::Body, 28), (Face::Title, 50), (Face::Body, 46)] {
            let mut buf = vec![0u32; 320 * 90];
            t.draw(&mut Canvas::new(&mut buf, 320, 90), face, px, 11, 61, 0xffffff, "Systems 8 Shelf");
            let at = |x: usize, y: usize| buf[y * 320 + x];
            for y in (0..90).step_by(2) {
                for x in (0..320).step_by(2) {
                    let block = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                    assert!(block.iter().all(|&v| v == block[0]), "{face:?} {px} px: half a screen pixel at ({x}, {y}): {block:x?}");
                }
            }
        }
        crate::scaled_layout::set_step((1024, 768), (1024, 768));
        assert_eq!(t.glyph(Face::Title, 37, 'H').0.height, 24, "a native screen: three canvas pixels per font pixel at 37 px");
        font_style::set_retro_letters(RetroLetters::Pixelify);
        let (narrow, wide) = (t.width(Face::Body, 28, "iiiiiiii"), t.width(Face::Body, 28, "MMMMMMMM"));
        assert!(narrow < wide, "Pixelify chosen: its narrow i ({narrow} against {wide})");
        font_style::set_retro_letters(RetroLetters::Departure);
    }


    /// `paint` the old way (a design canvas twice the size, reduced 2:1) and painted natively (n = 2), over `back`.
    fn old_and_new(w: u32, h: u32, back: u32, mut paint: impl FnMut(&mut Canvas)) -> (Vec<u32>, Vec<u32>) {
        crate::scaled_layout::set_step((w * 2, h * 2), (w, h));
        let mut design = vec![back; (w * h * 4) as usize];
        paint(&mut Canvas::new(&mut design, w * 2, h * 2));
        let mut old = vec![0u32; (w * h) as usize];
        crate::scaled_layout::ScaledFrame::default().downscale(&design, (w * 2, h * 2), &mut old, (w, h));
        let mut new = vec![back; (w * h) as usize];
        paint(&mut Canvas::screen(&mut new, (w, h), 2));
        (old, new)
    }

    /// The largest difference of one channel between the two pictures.
    fn worst((old, new): &(Vec<u32>, Vec<u32>)) -> u32 {
        old.iter().zip(new).map(|(a, b)| [0, 8, 16].iter().map(|s| ((a >> s) & 0xff).abs_diff((b >> s) & 0xff)).max().unwrap_or(0)).max().unwrap_or(0)
    }

    #[test]
    fn painted_natively_departure_mono_is_the_old_picture_bit_for_bit() {
        font_style::set_retro_letters(RetroLetters::Departure);
        let mut t = Text::builtin().pinned_to(FontStyle::Retro);
        // Even and odd places (a pixel face starts on the screen's grid either way), body and title sizes.
        for (x, baseline) in [(10, 60), (11, 61), (-7, 45)] {
            let pair = old_and_new(220, 70, 0x1b1712, |c| {
                t.draw(c, Face::Body, 28, x, baseline, 0xece9e1, "Systems 8 Shelf · Größe");
                t.draw(c, Face::Title, 50, x + 3, baseline + 50, 0xffcc00, "Link's Awakening DX 12");
                t.draw_right(c, Face::Body, 21, 430, 20, 0x88ff88, "B Back");
            });
            assert_eq!(worst(&pair), 0, "Departure Mono at {x},{baseline} differs from the old picture");
            assert!(pair.1.iter().any(|p| *p == 0xece9e1) && pair.1.iter().any(|p| *p == 0xffcc00), "the letters are there");
            // Its half step (three canvas pixels to a font pixel, `on_screen_grid`) is averaged per screen pixel as
            // Pixelify's and Barlow's edges are: the old picture within the same rounding.
            let half = old_and_new(220, 70, 0x1b1712, |c| {
                t.draw(c, Face::Title, 37, x + 3, baseline, 0xffcc00, "Link's Awakening DX 12");
                t.draw(c, Face::Body, 36, x, baseline + 50, 0xece9e1, "Systems 8 Shelf · Größe");
            });
            assert!(worst(&half) <= 2, "Departure Mono's half step at {x},{baseline}: {} steps apart", worst(&half));
        }
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    #[test]
    fn painted_natively_barlow_and_big_text_keep_their_soft_edges() {
        // The coverage is averaged per screen pixel once (the glyph cache's half glyphs), not each design pixel mixed
        // and then averaged: the same edges, at most a few steps of rounding apart.
        let mut t = Text::builtin();
        for (px, x) in [(28, 10), (30, 11), (36, 13), (50, 12), (67, 9)] {
            let pair = old_and_new(260, 60, 0x12161b, |c| {
                t.draw(c, Face::Body, px, x, 40, 0xece9e1, "Shelf Größe Wy");
                t.draw(c, Face::Title, px, x + 1, 95, 0x12161b, "Zelda");
            });
            let w = worst(&pair);
            assert!(w <= 2, "{px} px at {x}: {w} steps apart");
        }
        // The same glyph again from the cache, and at the other places within a screen pixel.
        let first = t.half.len();
        let _ = old_and_new(260, 60, 0x12161b, |c| {
            t.draw(c, Face::Body, 28, 10, 40, 0xece9e1, "Shelf Größe Wy");
        });
        assert_eq!(t.half.len(), first, "drawn again from the cache");
        // A title cut and faded at its edges (`draw_clipped`, a marquee).
        let pair = old_and_new(160, 40, 0x000000, |c| {
            t.draw_clipped(c, Face::Title, 44, -13.0, 60, 0xffffff, "A long scrolling title", (20, 280), (24, 24));
        });
        assert!(worst(&pair) <= 2, "the marquee: {} steps apart", worst(&pair));
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    /// Vietnamese in Retro's Departure Mono: every one of its 146 letters with marks has a glyph (76 added from the
    /// font's own pixels, `scripts/departure-vietnamese.py`), on the font's grid (no grey edge), and a tone mark over a
    /// circumflex or breve stands above it, not in it (ấ taller than â, Ấ than Â).
    #[test]
    fn every_vietnamese_letter_is_in_departure_mono_on_its_grid_with_stacked_marks_above() {
        let face = ttf_parser::Face::parse(crate::font_style::DEPARTURE, 0).unwrap();
        // Every letter Vietnamese writes with a mark (the bases a ă â e ê i o ô ơ u ư y đ and the tones), as NFC has them.
        let letters = "aàáãảạăằắẵẳặâầấẫẩậeèéẽẻẹêềếễểệiìíĩỉịoòóõỏọôồốỗổộơờớỡởợuùúũủụưừứữửựyỳýỹỷỵAÀÁÃẢẠĂẰẮẴẲẶÂẦẤẪẨẬEÈÉẼẺẸÊỀẾỄỂỆIÌÍĨỈỊOÒÓÕỎỌÔỒỐỖỔỘƠỜỚỠỞỢUÙÚŨỦỤƯỪỨỮỬỰYỲÝỸỶỴđĐ";
        assert_eq!(letters.chars().count(), 146);
        let missing: String = letters.chars().filter(|c| face.glyph_index(*c).is_none()).collect();
        assert!(missing.is_empty(), "Departure Mono lacks {missing}");
        let _style = font_style::for_this_thread(FontStyle::Retro, RetroLetters::Departure);
        let mut t = Text::builtin().pinned_to(FontStyle::Retro);
        for px in [24, 30, 44] {
            for ch in letters.chars() {
                let (_, bitmap) = t.glyph(Face::Body, px, ch).clone();
                assert!(!bitmap.is_empty() && bitmap.iter().all(|&v| v == 0 || v == 255), "{px} px {ch}: grey edges or no ink");
            }
            for (one, two) in [("â", "ấ"), ("ă", "ẳ"), ("Â", "Ấ"), ("Ê", "Ễ"), ("o", "ơ")] {
                let (a, b) = (ink(&mut t, Face::Body, px, one), ink(&mut t, Face::Body, px, two));
                assert!(b.1 < a.1 || one == "o" && b.2 > a.2, "{px} px: {two} {b:?} reaches above {one} {a:?} (or the horn to its right)");
            }
        }
    }

    /// Pixelify has none of Vietnamese's stacked marks: with the interface in Vietnamese, Retro paints with Departure
    /// Mono even when Settings says Retro Pixelify (`font_style::effective_letters`), every letter there; back in
    /// English, Pixelify as chosen.
    #[test]
    fn vietnamese_in_retro_pixelify_is_written_in_departure_mono() {
        let _style = font_style::for_this_thread(FontStyle::Retro, RetroLetters::Pixelify);
        {
            let _vi = crate::i18n::for_this_thread(crate::i18n::Lang::Vi);
            let mut t = Text::builtin().pinned_to(FontStyle::Retro);
            t.sync();
            assert_eq!(t.letters, RetroLetters::Departure);
            for ch in "ấệổữỳđƠ".chars() {
                let (x0, _, x1, _) = ink(&mut t, Face::Body, 30, &ch.to_string());
                assert!(x1 > x0, "{ch} has ink");
            }
        }
        let mut t = Text::builtin().pinned_to(FontStyle::Retro);
        t.sync();
        assert_eq!(t.letters, RetroLetters::Pixelify, "English: the player's choice");
    }

    /// Korean lines of the kind the interface says (until `ko.tsv` has its own): the Korean fonts' tests and the matrix.
    pub(crate) const KOREAN_SAMPLES: [&str; 5] = ["설정", "게임을 계속하려면 A를 누르세요", "저장 슬롯 3 · 오늘 11:41", "화면 밝기와 소리", "와이파이에 연결되지 않았습니다"];

    /// Hangul without any CJK font on the system (the Brick, the Android app, a desktop: `builtin` has none): every
    /// syllable of a Korean line is painted, in Barlow and in both of Retro's letters, never written in Latin letters,
    /// never a box or a gap.
    #[test]
    fn hangul_is_painted_from_the_shipped_fonts_in_every_style_without_a_system_font() {
        use crate::text_fallback::is_korean;
        for (style, letters) in font_style::ROW {
            let _style = font_style::for_this_thread(style, letters);
            for t in [Text::builtin().pinned_to(style), Text::builtin().with_fallback(Some(PathBuf::from("/nonexistent/NotoSansCJKsc-Regular.otf"))).pinned_to(style)] {
                let mut t = t;
                for face in [Face::Body, Face::Title, Face::Narrow] {
                    for px in [21, 28, 37, 50, 67] {
                        for s in KOREAN_SAMPLES {
                            assert!(matches!(t.translated(s), crate::i18n::Tr::Same(_)), "{style:?}: {s} is painted as it is");
                            for ch in s.chars().filter(|c| is_korean(*c)) {
                                let (x0, _, x1, _) = ink(&mut t, face, px, &ch.to_string());
                                assert!(x1 > x0, "{style:?} {letters:?} {face:?} {px} px: {ch} has ink");
                            }
                        }
                        assert_ne!(t.width(face, px, "한국어"), t.width(face, px, "Hangukeo"), "{style:?} {face:?} {px}");
                    }
                }
            }
        }
    }

    /// The Korean letters next to the face's own (`shipped_glyph`): on the same baseline (down at most a sixth of a
    /// capital, as Noto Sans KR's syllables and Galmuri's pixel do), at least as tall as the capitals (Pixelify's 10.5 screen pixels on 640x480 meet Galmuri's 11),
    /// at most half again (Galmuri's 11 pixels next to Pixelify's 7). In Retro every Galmuri pixel is the same whole
    /// number of the screen's pixels, no grey edge, on 640x480 (2 canvas pixels to one) as on a native screen.
    #[test]
    fn hangul_stands_on_the_baseline_a_little_taller_than_the_capitals_in_every_style() {
        for (style, letters) in font_style::ROW {
            let _style = font_style::for_this_thread(style, letters);
            for panel in [(1280, 960), (640, 480)] {
                crate::scaled_layout::set_step((1280, 960), panel);
                let step = crate::scaled_layout::step() as usize;
                let mut t = Text::builtin().pinned_to(style);
                for face in [Face::Body, Face::Title] {
                    for px in [21, 28, 30, 37, 44, 50, 67, 96] {
                        let cap = ink(&mut t, face, px, "H");
                        let ko = ink(&mut t, face, px, "한");
                        let (ch, kh) = (cap.3 - cap.1, ko.3 - ko.1);
                        let at = format!("{style:?} {letters:?} {face:?} {px} px on {panel:?}: 한 {ko:?} next to H {cap:?}");
                        // Departure Mono's half step on 640x480 (`on_screen_grid`): Galmuri the step smaller, crisp,
                        // its 11 pixels next to capitals of 8 x 1.5.
                        let half = style == FontStyle::Retro && step == 2 && ch == 24 && letters == RetroLetters::Departure;
                        assert!((kh >= ch || half && kh * 12 >= ch * 11) && kh * 5 <= ch * 8, "{at}: as high as the capitals and up to 60 % more");
                        assert!(ko.3 >= cap.3 && (ko.3 - cap.3) * 6 <= ch.max(6), "{at}: on the baseline");
                        if style == FontStyle::Retro {
                            let (m, bitmap) = t.glyph(face, px, '한').clone();
                            assert!(bitmap.iter().all(|&v| v == 0 || v == 255), "{at}: grey edges");
                            let n = m.height / crate::text_fallback::KOREAN_PIXEL_ROWS as usize;
                            assert!(n >= step && n % step == 0 && m.height % n == 0, "{at}: a Galmuri pixel of {n} canvas pixels");
                        }
                    }
                }
            }
        }
        crate::scaled_layout::set_step((1280, 960), (1280, 960));
    }

    /// Hangul goes into the fallback glyphs' share (`FALLBACK_BYTES`), as the system font's letters do: a Korean
    /// library on the search's big letter flash cannot grow the cache past it (the Brick and the Plus have 1 GB).
    #[test]
    fn korean_glyphs_never_take_more_than_the_fallback_share_of_memory() {
        let mut t = Text::builtin();
        let syllables: Vec<char> = ('가'..='힣').filter(|c| crate::text_fallback::korean_has(*c)).collect();
        assert_eq!(syllables.len(), 2350, "KS X 1001's syllables");
        let mut most = 0;
        for &ch in syllables.iter().step_by(3) {
            t.width(Face::Title, 160, &ch.to_string());
            most = most.max(t.fallback_cache().0);
        }
        assert!(most > FALLBACK_BYTES / 2, "the big letters did fill it: {most}");
        assert!(most <= FALLBACK_BYTES + 64 * 1024, "at most one glyph past the limit: {most}");
        assert!(t.fallback_cache().1 < syllables.len() / 3, "emptied on the way: {:?}", t.fallback_cache());
        let mut fresh = Text::builtin();
        assert_eq!(ink(&mut t, Face::Title, 50, "가나"), ink(&mut fresh, Face::Title, 50, "가나"), "drawn again the same");
    }

    /// Chinese lines of the kind the interface says, and a Japanese game's name: the Chinese fonts' tests.
    pub(crate) const CHINESE_SAMPLES: [&str; 5] = ["设置", "按 A 继续游戏", "存档栏位 3 · 今天 11:41", "屏幕亮度和声音（大字）", "ファイナルファンタジーVI"];

    /// Hanzi and kana without any CJK font on the system (the Brick, the Android app, a desktop: `builtin` has none):
    /// every letter of a Chinese line and of a Japanese name is painted from the shipped fonts, in Barlow and in both of
    /// Retro's letters, never written in Latin letters, never a box or a gap.
    #[test]
    fn hanzi_and_kana_are_painted_from_the_shipped_fonts_in_every_style_without_a_system_font() {
        use crate::text_fallback::is_cjk;
        for (style, letters) in font_style::ROW {
            let _style = font_style::for_this_thread(style, letters);
            let mut t = Text::builtin().with_fallback(Some(PathBuf::from("/nonexistent/NotoSansCJKsc-Regular.otf"))).pinned_to(style);
            for face in [Face::Body, Face::Title, Face::Narrow] {
                for px in [21, 28, 37, 50, 67] {
                    for s in CHINESE_SAMPLES {
                        assert_eq!(&*t.drawable(crate::i18n::Tr::Same(s)), s, "{style:?}: {s} is painted as it is, not in Latin letters");
                        for ch in s.chars().filter(|c| is_cjk(*c) && !c.is_whitespace() && *c != '\u{3000}') {
                            let (x0, _, x1, _) = ink(&mut t, face, px, &ch.to_string());
                            assert!(x1 > x0, "{style:?} {letters:?} {face:?} {px} px: {ch} has ink");
                        }
                    }
                }
            }
        }
    }

    /// The ideographs next to the face's own (`shipped_glyph`), as hangul: on the baseline, as tall as the capitals and
    /// up to 60 % more; in Retro Fusion Pixel on whole screen pixels, 11 of its pixels high like Galmuri's syllables, and
    /// as high as hangul on the same line.
    #[test]
    fn hanzi_stand_on_the_baseline_a_little_taller_than_the_capitals_and_level_with_hangul_in_every_style() {
        for (style, letters) in font_style::ROW {
            let _style = font_style::for_this_thread(style, letters);
            for panel in [(1280, 960), (640, 480)] {
                crate::scaled_layout::set_step((1280, 960), panel);
                let step = crate::scaled_layout::step() as usize;
                let mut t = Text::builtin().pinned_to(style);
                for face in [Face::Body, Face::Title] {
                    for px in [21, 28, 30, 37, 44, 50, 67, 96] {
                        let cap = ink(&mut t, face, px, "H");
                        let zh = ink(&mut t, face, px, "国");
                        let (ch, zh_h) = (cap.3 - cap.1, zh.3 - zh.1);
                        let at = format!("{style:?} {letters:?} {face:?} {px} px on {panel:?}: 国 {zh:?} next to H {cap:?}");
                        let half = style == FontStyle::Retro && step == 2 && ch == 24 && letters == RetroLetters::Departure;
                        assert!((zh_h >= ch || half && zh_h * 12 >= ch * 11) && zh_h * 5 <= ch * 8, "{at}: as high as the capitals and up to 60 % more");
                        assert!(zh.3 >= cap.3 && (zh.3 - cap.3) * 6 <= ch.max(6), "{at}: on the baseline");
                        if style == FontStyle::Retro {
                            let ko = ink(&mut t, face, px, "한");
                            assert_eq!((zh.1, zh.3), (ko.1, ko.3), "{at}: level with 한 {ko:?}");
                            let (m, bitmap) = t.glyph(face, px, '国').clone();
                            assert!(bitmap.iter().all(|&v| v == 0 || v == 255), "{at}: grey edges");
                            let n = m.height / crate::text_fallback::KOREAN_PIXEL_ROWS as usize;
                            assert!(n >= step && n % step == 0 && m.height % n == 0, "{at}: a Fusion pixel of {n} canvas pixels");
                        }
                    }
                }
            }
        }
        crate::scaled_layout::set_step((1280, 960), (1280, 960));
    }

    /// Switching to Japanese draws ideographs anew in their Japanese forms, and back again: no glyph of the other
    /// forms stays in the cache (`sync` drops them when the language changes).
    #[test]
    fn a_kanji_changes_its_form_with_the_interface_language() {
        let pixels = |t: &mut Text| {
            let mut buf = vec![0u32; 200 * 120];
            t.draw(&mut Canvas::new(&mut buf, 200, 120), Face::Body, 60, 10, 90, 0xffffff, "直");
            buf
        };
        let mut t = Text::builtin();
        t.set_translate(false);
        let chinese = pixels(&mut t);
        let japanese = {
            let _ja = crate::i18n::for_this_thread(crate::i18n::Lang::Ja);
            pixels(&mut t)
        };
        assert_ne!(chinese, japanese, "Japanese forms in a Japanese interface");
        assert_eq!(pixels(&mut t), chinese, "and the Chinese ones again after it");
    }

    /// Chinese has no spaces: a line breaks between any two hanzi, never before 。，、）」 nor after （「 (kinsoku), Latin
    /// letters in it stay whole, every line within the room and nothing lost; `title_px` counts a hanzi as a word.
    #[test]
    fn a_chinese_line_wraps_between_hanzi_but_not_before_closing_marks_or_after_opening_ones() {
        let mut t = Text::builtin();
        t.set_translate(false);
        let s = "无法连接到无线网络。请检查密码（区分大小写），然后按A重试。";
        for room in [120, 160, 200, 260, 330] {
            let lines = t.wrap(Face::Body, 28, s, room);
            assert!(lines.len() >= 2, "{room}: {lines:?}");
            assert_eq!(lines.concat(), s, "{room}: nothing lost");
            for l in &lines {
                assert!(t.width(Face::Body, 28, l) <= room, "{room}: {l} within the room");
                let (first, last) = (l.chars().next().unwrap(), l.chars().last().unwrap());
                assert!(!NO_LINE_START.contains(first), "{room}: {l} starts with {first}");
                assert!(!NO_LINE_END.contains(last), "{room}: {l} ends with {last}");
            }
        }
        let units: Vec<&str> = line_units("连接Wi-Fi后按（A）键。").into_iter().map(|(_, u)| u).collect();
        assert_eq!(units, ["连", "接", "Wi-Fi", "后", "按", "（A）", "键。"]);
        assert_eq!(line_units("Game Boy 游戏").iter().map(|&(g, u)| format!("{g}{u}")).collect::<String>(), " Game Boy 游戏");
        let one = t.width(Face::Title, 44, "设") + 2;
        assert!(t.words_fit(Face::Title, 44, "设置菜单", one), "every hanzi fits on its own");
        // A sentence's last line of several hanzi is no widow: the line before keeps its hanzi, and a one-hanzi last line
        // takes the hanzi before it, without a space (24.11.2026: "最近玩 self-hosted" stood alone on the first line).
        let prose = "最近玩 self-hosted 过的游戏。正在下载更新存储卡剩余空间不足请重新连接。";
        let squeeze = |l: &str| l.replace(' ', "");
        for room in [300, 360, 420, 520, 640] {
            let lines = t.wrap_prose(Face::Body, 24, prose, room);
            assert_eq!(lines.iter().map(|l| squeeze(l)).collect::<String>(), squeeze(prose), "{room}: nothing lost: {lines:?}");
            assert!(lines.iter().all(|l| t.width(Face::Body, 24, l) <= room), "{room}: {lines:?}");
            if room >= t.width(Face::Body, 24, "最近玩 self-hosted 过的游戏") {
                assert_ne!(lines[0], "最近玩 self-hosted", "{room}: the first line keeps what fits: {lines:?}");
            }
            assert!(lines.last().unwrap().chars().count() >= 2, "{room}: a lone hanzi: {lines:?}");
        }
    }

    /// Every painter that breaks lines by itself takes its units from `line_units`: one that split at spaces and measured
    /// the pieces left a Chinese note whole, past the screen's edge (Updates page, 24.11.2026). A loop over
    /// `split_whitespace()` (or `split(' ')`) with a width measured within the next lines is that mistake again. The
    /// manual's own pages are English and stay as they are.
    #[test]
    fn no_painter_breaks_lines_at_spaces_by_itself() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    dirs.push(path);
                    continue;
                }
                let name = path.strip_prefix(&root).unwrap().to_string_lossy().to_string();
                if !name.ends_with(".rs") || name.ends_with("_tests.rs") || name == "manual.rs" {
                    continue;
                }
                let src = std::fs::read_to_string(&path).unwrap();
                let src = src.split("#[cfg(test)]").next().unwrap_or("");
                let lines: Vec<&str> = src.lines().collect();
                for (i, l) in lines.iter().enumerate() {
                    let splits = l.contains("split_whitespace()") || l.contains("split(' ')");
                    if splits && l.trim_start().starts_with("for ") && lines[i..(i + 4).min(lines.len())].iter().any(|n| n.contains("width")) {
                        found.push(format!("src/{name}:{}: {}", i + 1, l.trim()));
                    }
                }
            }
        }
        assert!(found.is_empty(), "lines broken at spaces by hand (take text::line_units):\n{}", found.join("\n"));
    }

    /// Korean breaks between words as the other languages do; a word wider than the line alone between syllables,
    /// each piece within the line and nothing lost.
    #[test]
    fn a_korean_line_wraps_between_words_and_a_too_long_word_between_syllables() {
        let mut t = Text::builtin();
        let max = t.width(Face::Body, 28, "게임을 계속하려면") + 2;
        assert_eq!(t.wrap(Face::Body, 28, "게임을 계속하려면 A를 누르세요", max), ["게임을 계속하려면", "A를 누르세요"]);
        let long = "초고속인터넷서비스가입신청서작성방법안내";
        let lines = t.wrap(Face::Body, 28, long, 200);
        assert!(lines.len() >= 2, "{lines:?}");
        assert!(lines.iter().all(|l| t.width(Face::Body, 28, l) <= 200), "{lines:?}");
        assert_eq!(lines.concat(), long);
    }

    /// A library of Korean names is drawn ahead on the names' thread from the shipped font, even without a system CJK
    /// font (the Brick), the same glyphs a frame would draw.
    #[test]
    fn korean_names_are_drawn_ahead_without_a_system_font_as_a_frame_draws_them() {
        let mut t = Text::builtin();
        t.prewarm_names(["젤다의 전설", "마리오 카트"]);
        t.finish_prewarm();
        assert!(t.fallback_cache().1 > 0, "drawn ahead: {:?}", t.fallback_cache());
        let px = crate::type_scale::px(37);
        let ahead = t.glyph(Face::Title, px, '젤').clone();
        let mut fresh = Text::builtin();
        let now = fresh.glyph(Face::Title, px, '젤').clone();
        assert_eq!((ahead.0.width, ahead.0.height, ahead.0.xmin, ahead.0.ymin, &ahead.1), (now.0.width, now.0.height, now.0.xmin, now.0.ymin, &now.1));
    }

    /// The capitals' height in screen pixels and how many of its pixels are blended (neither the colour nor the
    /// background) for `sample` drawn with `letters` at `size` on the 2:1 panel `step_for` sets (`Canvas::screen`).
    fn screen_cap(letters: RetroLetters, size: crate::type_scale::TextSize, face: Face, design: u32, sample: &str) -> (i32, usize) {
        let (bg, fg) = (0x101010u32, 0xf0f0f0u32);
        let _style = crate::font_style::for_this_thread(FontStyle::Retro, letters);
        crate::type_scale::set(size);
        let mut text = Text::new();
        let (w, h) = (720usize, 120usize);
        let mut buf = vec![0xff00_0000 | bg; w * h];
        let mut c = Canvas::screen(&mut buf, (w as u32, h as u32), 2);
        text.draw(&mut c, face, design, 21, 181, fg, sample);
        let (mut top, mut bottom, mut blended) = (h as i32, -1i32, 0usize);
        for (i, p) in buf.iter().enumerate() {
            let p = p & 0x00ff_ffff;
            if p != bg {
                top = top.min((i / w) as i32);
                bottom = bottom.max((i / w) as i32);
                blended += (p != fg) as usize;
            }
        }
        crate::type_scale::set(crate::type_scale::TextSize::Normal);
        (bottom - top + 1, blended)
    }

    /// Retro's Departure Mono in Normal on the 2:1 small panels (640x480 at 4" and without a known size, the 720x720
    /// square's pages): its rows and headings one step under Large's, never Large's own size, and its descriptions,
    /// hint bar and Home lines one and a half screen pixels per font pixel (12 px capitals), never the one screen
    /// pixel (8 px) that was too small to read on a 4" 640x480 panel; within a font pixel of Pixelify's Normal at
    /// each size. The RG40XX V showed rows as large as Large's and notes at 8 px (a tester's photos of 0.11.1).
    #[test]
    fn retro_departure_normal_on_2_to_1_panels_reads_like_pixelify_and_stays_under_large() {
        use crate::type_scale::TextSize::{Large, Normal};
        let panels = [
            ("640x480 4in", (1280, 960), (640, 480), crate::type_scale::density_for(Some(4.0), (640, 480), (1280, 960), (640, 480)), 1.0),
            ("640x480", (1280, 960), (640, 480), None, 1.0),
            ("720x720", (1440, 1440), (720, 720), crate::type_scale::density_for(Some(3.92), (720, 720), (1440, 1440), (720, 720)), crate::type_scale::SQUARE_PAGE),
        ];
        // Rows (36), headings (37), the hint bar (`kit::SMALL`), descriptions and Home's lines (28), a footer
        // explanation a step smaller (`title_block::smaller`), small notes (24).
        let rows = [(Face::Body, 36u32), (Face::Title, 37)];
        let notes = [(Face::Body, crate::kit::SMALL), (Face::Body, 28), (Face::Body, crate::title_block::smaller(crate::kit::SMALL)), (Face::Body, 24)];
        for (name, canvas, screen, density, factor) in panels {
            crate::scaled_layout::set_step(canvas, screen);
            crate::type_scale::set_density(density);
            let _page = crate::type_scale::panel(factor);
            for (face, design) in rows.into_iter().chain(notes) {
                let at = format!("{name} {face:?} {design}");
                let (dep, dep_blend) = screen_cap(RetroLetters::Departure, Normal, face, design, "H");
                let (dep_large, _) = screen_cap(RetroLetters::Departure, Large, face, design, "H");
                let (pix, _) = screen_cap(RetroLetters::Pixelify, Normal, face, design, "H");
                assert!(dep >= 12, "{at}: Departure Normal capitals {dep} px, one screen pixel per font pixel is too small");
                assert!(dep <= dep_large, "{at}: Departure Normal {dep} px over Large {dep_large} px");
                // Never notably smaller than Pixelify's; at the sizes pages use most, within a font pixel of it (a small
                // note stands a half step over Pixelify's on 640x480, whose own half step begins a little higher).
                assert!(dep + 2 >= pix && (design < 28 || dep <= pix + 2), "{at}: Departure Normal {dep} px, Pixelify Normal {pix} px");
                if dep == 12 {
                    // The half step is painted as Pixelify's: each screen pixel the mean of its canvas pixels.
                    assert!(dep_blend > 0, "{at}: the half step is averaged per screen pixel");
                }
                // Rows, headings, body text and the hint bar a step under Large's; small notes (under 28) may share
                // Large's half step, as Pixelify's do.
                if screen == (640, 480) && design >= 28 {
                    assert!(dep < dep_large, "{at}: Departure Normal {dep} px as large as Large {dep_large} px");
                }
            }
            // A whole line as the hint bar and Home's line paint it: as high as its capitals' step, nothing cut.
            for (face, design, line) in [(Face::Body, crate::kit::SMALL, "B Back  < > Change  X Shortcuts"), (Face::Body, 28, "Game Boy Advance · 28 min ago · 3 h 53 min played")] {
                let (h, _) = screen_cap(RetroLetters::Departure, Normal, face, design, line);
                let (cap, _) = screen_cap(RetroLetters::Departure, Normal, face, design, "H");
                assert!(h >= cap && h <= cap * 3 / 2 + 2, "{name}: \"{line}\" {h} px high next to capitals of {cap} px");
            }
        }
        crate::type_scale::set_density(None);
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    /// On 640x480 (`step = 2`), whole screen pixels where Retro paints a whole step: Large's rows and body text at two
    /// screen pixels (16 px Departure Mono, 14 px Pixelify Sans), Pixelify's Normal rows at two as well, all without a
    /// blended pixel, even at odd places.
    #[test]
    fn retro_whole_steps_stay_crisp_on_640x480() {
        use crate::type_scale::TextSize::{Large, Normal};
        crate::scaled_layout::set_step((1280, 960), (640, 480));
        crate::type_scale::set_density(crate::type_scale::density_for(Some(4.0), (640, 480), (1280, 960), (640, 480)));
        for (letters, size, face, design, cap) in [
            (RetroLetters::Departure, Large, Face::Body, 28, 16),
            (RetroLetters::Departure, Large, Face::Body, 36, 16),
            (RetroLetters::Departure, Large, Face::Title, 37, 16),
            (RetroLetters::Departure, Normal, Face::Body, 21, 8),
            (RetroLetters::Departure, Normal, Face::Title, 48, 16),
            (RetroLetters::Pixelify, Normal, Face::Body, 36, 14),
            (RetroLetters::Pixelify, Normal, Face::Title, 37, 14),
            (RetroLetters::Pixelify, Large, Face::Body, 28, 14),
        ] {
            assert_eq!(screen_cap(letters, size, face, design, "H"), (cap, 0), "{letters:?} {size:?} {face:?} {design}");
        }
        let (_, word) = screen_cap(RetroLetters::Departure, Large, Face::Body, 36, "Settings 8B");
        assert_eq!(word, 0, "Departure Large row: a word stays crisp");
        let (_, word) = screen_cap(RetroLetters::Pixelify, Normal, Face::Body, 36, "Settings 8B");
        assert_eq!(word, 0, "Pixelify Normal row: a word with descenders and digits stays crisp");
        crate::type_scale::set_density(None);
        crate::scaled_layout::set_step((1240, 1080), (1240, 1080));
    }

    #[test]
    fn text_new_reuses_shared_embedded_barlow_faces() {
        let a = Text::new();
        let b = Text::builtin();
        if !a.themed[0] {
            assert!(Arc::ptr_eq(&a.base[0], &b.base[0]), "Text::new must share parsed embedded title font with Text::builtin");
        }
        if !a.themed[1] {
            assert!(Arc::ptr_eq(&a.base[1], &b.base[1]), "Text::new must share parsed embedded body font with Text::builtin");
        }
    }
}
